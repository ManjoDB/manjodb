import { readdirSync, readFileSync } from 'node:fs';
import { checkCorpus } from './check-corpus.mjs';
import { checkSql } from './corpus/tasks/compare/compare.mjs';

const version = readFileSync(new URL('./VERSION', import.meta.url), 'utf8').trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  console.error(`spec/VERSION is not a MAJOR.MINOR.PATCH version: ${version}`);
  process.exit(1);
}
console.log(`spec ${version}`);

for (const file of readdirSync(new URL('.', import.meta.url), { recursive: true })) {
  if (!file.endsWith('.json')) continue;
  try {
    JSON.parse(readFileSync(new URL(file.replaceAll('\\', '/'), import.meta.url), 'utf8'));
  } catch (error) {
    console.error(`spec/${file}: ${error.message}`);
    process.exit(1);
  }
}

const CATEGORIES = new Set([
  'syntax', 'binding', 'type', 'unsupported', 'auth', 'constraint', 'requirement_failed',
  'not_found', 'conflict', 'idempotency_conflict', 'budget', 'overloaded', 'writer_busy',
  'cancelled', 'storage', 'internal',
]);
const { errors } = JSON.parse(readFileSync(new URL('./errors.json', import.meta.url), 'utf8'));
const seen = new Set();
const fail = (message) => {
  console.error(`spec/errors.json: ${message}`);
  process.exit(1);
};
if (errors.length === 0) fail('the registry is empty');
for (const { code, name, category, retryable } of errors) {
  if (!/^[QCTP]\d{4}$/.test(code)) fail(`bad code ${code}`);
  if (!/^[a-z]+(_[a-z]+)*$/.test(name)) fail(`${code}: bad name ${name}`);
  if (!CATEGORIES.has(category)) fail(`${code}: unknown category ${category}`);
  if (!['no', 'same_request', 'after_backoff'].includes(retryable)) fail(`${code}: bad retryable ${retryable}`);
  for (const key of [code, name]) {
    if (seen.has(key)) fail(`${key} is used twice`);
    seen.add(key);
  }
}

checkCorpus(new Set(errors.map((e) => e.name)));

const comparison = await checkSql();
if (comparison.problems.length > 0) {
  for (const problem of comparison.problems) console.error(`spec/corpus/tasks/compare: ${problem}`);
  process.exit(1);
}
console.log(`comparison tasks ${comparison.tasks}`);
