// Asks ManjoDB and PostgreSQL the same questions, and compares answers, speed, and code.
//
//   docker run -d --rm --name packages-pg -e POSTGRES_HOST_AUTH_METHOD=trust \
//     -p 127.0.0.1:55432:5432 postgres:18-alpine
//   POSTGRES_URL=postgres://postgres@127.0.0.1:55432/postgres node src/compare.ts
import assert from 'node:assert/strict';
import { mkdtempSync } from 'node:fs';
import { readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ManjoServer } from './manjo-server.ts';
import { ManjoStore } from './manjo-store.ts';
import type { PackageList } from './package-list.ts';
import type { Impact, PackageStore } from './package-store.ts';
import { openPostgres } from './postgres-database.ts';
import { PostgresStore } from './postgres-store.ts';
import { readProjectPackages } from './project-packages.ts';
import { settings } from './settings.ts';

const EMPTY_LIST: PackageList = { packages: [], dependencies: [] };
const SEARCHES = ['zod', 'serde', 'a', 'types', 'parser'];

const CODE_FILES = {
  ManjoDB: ['src/manjo-store.ts', 'src/schema.ts'],
  PostgreSQL: ['src/postgres-store.ts', 'postgres-schema.sql'],
};

/** Describes an impact, so that two databases can be compared. The chains may differ. */
function describeImpact(impact: Impact | undefined): string[] {
  const affected = impact?.affected ?? [];

  return affected.map((item) => `${item.chain.length} ${item.package.key}`).toSorted();
}

async function measure(work: () => Promise<unknown>): Promise<number> {
  const startedAt = performance.now();
  await work();

  return performance.now() - startedAt;
}

function describeTimes(times: number[]): string {
  const sorted = times.toSorted((first, second) => first - second);
  const median = sorted[Math.floor(sorted.length / 2)];
  const slowest = sorted[sorted.length - 1];

  return `median ${median.toFixed(1)} ms, slowest ${slowest.toFixed(1)} ms`;
}

async function measureStore(name: string, store: PackageStore, list: PackageList): Promise<void> {
  await store.importPackages(EMPTY_LIST);
  const importTime = await measure(() => store.importPackages(list));
  const againTime = await measure(() => store.importPackages(list));

  // The first round is only to warm up.
  await measureImpacts(store, list);
  const impactTimes = await measureImpacts(store, list);
  const searchTimes: number[] = [];
  for (const text of [...SEARCHES, ...SEARCHES, ...SEARCHES]) {
    searchTimes.push(await measure(() => store.findPackages(text)));
  }

  console.log(`${name}
  first import: ${importTime.toFixed(0)} ms, the same again: ${againTime.toFixed(0)} ms
  impact: ${describeTimes(impactTimes)}
  search: ${describeTimes(searchTimes)}`);
}

async function measureImpacts(store: PackageStore, list: PackageList): Promise<number[]> {
  const times: number[] = [];
  for (const { key } of list.packages) {
    times.push(await measure(() => store.findImpact(key)));
  }

  return times;
}

async function compareAnswers(first: PackageStore, second: PackageStore, list: PackageList) {
  for (const { key } of list.packages) {
    const firstAnswer = describeImpact(await first.findImpact(key));
    assert.deepEqual(firstAnswer, describeImpact(await second.findImpact(key)), key);
  }

  console.log(`The impact of all ${list.packages.length} packages is the same in both.`);
}

async function countCodeLines(files: string[]): Promise<number> {
  let count = 0;
  for (const file of files) {
    const text = await readFile(new URL(`../${file}`, import.meta.url), 'utf8');
    const lines = text.split('\n').map((line) => line.trim());
    count += lines.filter((line) => line !== '' && !/^(\/\/|\/\*|\*|--)/.test(line)).length;
  }

  return count;
}

assert.ok(settings.POSTGRES_URL, 'set POSTGRES_URL, as the first lines of this file say');
const pool = await openPostgres(settings.POSTGRES_URL);
const folder = mkdtempSync(join(tmpdir(), 'manjo-compare-'));
const manjoServer = await ManjoServer.start(join(folder, 'database'));
const manjoStore = new ManjoStore(manjoServer.client);
const postgresStore = new PostgresStore(pool);
const list = await readProjectPackages();

await measureStore('ManjoDB', manjoStore, list);
await measureStore('PostgreSQL', postgresStore, list);
await pool.query('SELECT 1');
console.log(`  one empty question: ${(await measure(() => pool.query('SELECT 1'))).toFixed(1)} ms`);
await compareAnswers(manjoStore, postgresStore, list);

for (const [name, files] of Object.entries(CODE_FILES)) {
  console.log(`${name}: ${await countCodeLines(files)} lines of code, without comments`);
}

await pool.end();
manjoServer.stop();
