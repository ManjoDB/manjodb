// Runs the reference tasks in MQL and compares every answer with expected.mjs.
//
//   node bench/tasks/check.mjs [adversarial|small|medium] [--release] [--tools | --engine] [--only d1|d2]
//       [--database folder] [--out results.json] [--patience seconds] [--task D1-09]
//
// A task that a budget refuses is run again with larger budgets, and both
// outcomes are reported. With `--tools` the questions go through the tools for
// agents, to the engine, and nothing has larger budgets. With `--engine` they go to
// the engine through its example `ask-engine`. The medium set needs that: the evaluator in
// memory cannot hold it. `--database` takes a folder that `manjo load` made before.
import { execFile, spawn } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { promisify } from 'node:util';

import { write } from '../datasets/generate.mjs';
import { loadCompact } from './compact.mjs';
import { chains, expected, inputs, load } from './expected.mjs';
import { tasks } from './mql.mjs';
import { openTools } from './tools.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));

export const LARGER = ['--records', '200000', '--edges', '2000000', '--seconds', '20'];
const LARGER_FOR_ENGINE = ['--megabytes', '100', '--edges', '2000000', '--seconds', '20'];
/** An answer that takes longer than this to fetch counts as refused. */
let patience = 20_000;

class Refused extends Error {}

/** One evaluator process on one fixture. */
function open(program, fixture, limits) {
  const child = spawn(program, [fixture, ...limits], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const db = { requests: 0, closed: new Promise((end) => child.once('exit', end)) };
  const ask = async (request) => {
    child.stdin.write(JSON.stringify(request) + '\n');
    const { value, done } = await lines.next();
    if (done) throw new Error('the evaluator stopped');
    const response = JSON.parse(value);
    if (!response.error) return response;
    const { name, message, cursor } = response.error;
    // It found nothing yet, and can go on.
    if (cursor) return { rows: [], columns: [], page: { cursor, has_more: true } };
    // A key that nothing has is an empty answer for a query, but an error for a path.
    throw ['budget_exceeded', 'deadline_exceeded'].includes(name) ? new Refused(message) : new Error(message);
  };
  return Object.assign(db, {
    async query(text, params = {}) {
      db.requests += 1;
      const began = performance.now();
      const rows = [];
      for (let cursor = null; ; ) {
        const page = cursor
          ? { query: `${text} after $page`, params: { ...params, page: cursor } }
          : { query: text, params };
        const response = await ask(page);
        const names = response.columns.map((column) => column.name);
        for (const row of response.rows) rows.push(names.map((name) => row[name]));
        cursor = response.page.cursor;
        if (!response.page.has_more) return rows;
        if (performance.now() - began > patience) throw new Refused(`the test stopped reading after ${rows.length} rows`);
        if (!cursor) throw new Error('there are more rows, and no way to fetch them');
      }
    },
    reach: (request) => ((db.requests += 1), ask({ reach: request })),
    shortestPath: (request) => ((db.requests += 1), ask({ shortest_path: request })),
    close: () => child.stdin.end(),
  });
}

const sorted = (rows) => rows.map((row) => JSON.stringify(row)).sort();

/** What differs between an answer and the right one, or `null`. */
export function compare(g, task, input, answer) {
  const read = chains[task] ? answer.map((row) => chains[task](g, input, row)) : answer;
  const [found, right] = [sorted(read), sorted(expected[task](g, input))];
  if (JSON.stringify(found) === JSON.stringify(right)) return null;
  const [has, needs] = [new Set(found), new Set(right)];
  const extra = found.filter((row) => !needs.has(row));
  const missing = right.filter((row) => !has.has(row));
  return `${JSON.stringify(input)}: ${found.length} rows, not ${right.length}; extra ${extra.slice(0, 2)}; missing ${missing.slice(0, 2)}`;
}

/** Runs one application's tasks on one dataset. */
export async function check(app, scale, { release = false, tools = false, engine = false, database: given, only } = {}) {
  const profile = release ? ['--release'] : [];
  const run = promisify(execFile);
  const cargo = (...what) => run('cargo', ['build', '-q', ...what, ...profile], { cwd: root });
  const example = engine ? 'ask-engine' : 'ask';
  if (tools || engine) await cargo('-p', 'manjo');
  if (!tools) await cargo('-p', engine ? 'manjo-engine' : 'manjo-ref', '--example', example);
  const file = process.platform === 'win32' ? '.exe' : '';
  const target = join(root, 'target', release ? 'release' : 'debug');
  const manjo = join(target, `manjo${file}`);
  const program = tools ? manjo : join(target, 'examples', `${example}${file}`);
  const folder = mkdtempSync(join(tmpdir(), 'manjo-tasks-'));
  const opened = [];
  try {
    if (!given) write(app, scale, folder);
    const database = given ?? join(folder, 'database');
    if ((tools || engine) && !given) await run(manjo, ['load', folder, '--data-dir', database]);
    const g = scale === 'medium' ? loadCompact(app, scale) : load(app, scale);
    const start = async (limits) => {
      const db = tools ? await openTools(program, database, Refused) : open(program, engine ? database : folder, limits);
      opened.push(db);
      return db;
    };
    const report = new Map();
    // First all of it with the usual budgets, and then what was refused with larger
    // ones: only one program at a time can have a database open.
    let left = Object.keys(tasks).filter((task) => task.startsWith(app.toUpperCase()) && (!only || task === only))
      .flatMap((task) => inputs[task][scale].map((input) => ({ task, input })));
    for (const { task } of left) {
      const { client = [], wholeType = false } = tasks[task];
      if (!report.has(task)) report.set(task, { task, inputs: inputs[task][scale].length, client, wholeType, wrong: [], refused: 0, stillRefused: 0, reasons: [], requests: new Set(), seconds: 0, slowestInMs: 0 });
    }
    for (const limits of tools ? [[]] : [[], engine ? LARGER_FOR_ENGINE : LARGER]) {
      if (!left.length) break;
      const db = await start(limits);
      const refused = [];
      for (const { task, input } of left) {
        const result = report.get(task);
        const before = db.requests;
        const began = performance.now();
        try {
          const answer = await tasks[task].run(db, input);
          const took = performance.now() - began;
          result.seconds = Math.max(result.seconds, took / 1000);
          if (!limits.length) result.slowestInMs = Math.max(result.slowestInMs, took);
          result.requests.add(db.requests - before);
          const difference = compare(g, task, input, answer);
          if (difference) result.wrong.push(difference);
        } catch (error) {
          if (!(error instanceof Refused)) throw new Error(`${task} ${JSON.stringify(input)}: ${error.message}`);
          result[limits.length ? 'stillRefused' : 'refused'] += 1;
          result.reasons.push(`${JSON.stringify(input)}, ${limits.length ? 'larger' : 'default'} budgets: ${error.message}`);
          refused.push({ task, input });
        }
      }
      left = refused;
      db.close();
      await db.closed;
    }
    if (tools) for (const result of report.values()) result.stillRefused = result.refused;
    return [...report.values()];
  } finally {
    for (const db of opened) db.close();
    await Promise.all(opened.map((db) => db.closed));
    rmSync(folder, { recursive: true, maxRetries: 10, retryDelay: 200 });
  }
}

async function main(argv) {
  const has = (name) => argv.includes(name);
  const value = (name) => (has(name) ? argv.splice(argv.indexOf(name), 2)[1] : undefined);
  const [only, database, out, seconds, task] = ['--only', '--database', '--out', '--patience', '--task'].map(value);
  if (seconds) patience = Number(seconds) * 1000;
  const options = { release: has('--release'), tools: has('--tools'), engine: has('--engine'), database, only: task };
  const scale = argv.find((arg) => !arg.startsWith('--')) ?? 'adversarial';
  const apps = only ? [only] : ['d1', 'd2'];
  const reports = await Promise.all(apps.map((app) => check(app, scale, options)));
  if (out) {
    const plain = reports.flat().map((r) => ({ ...r, requests: [...r.requests], slowestInMs: Math.round(r.slowestInMs) }));
    writeFileSync(out, JSON.stringify({ scale, ...options, database: undefined, tasks: plain }, null, 2) + '\n');
  }
  const rows = reports.flat().map((r) => ({
    task: r.task,
    inputs: r.inputs,
    wrong: r.wrong.length,
    'refused by default budgets': r.refused,
    'refused by larger ones': r.stillRefused,
    requests: [...r.requests].join('/'),
    'client work': r.client.join(', ') + (r.wholeType ? ' (whole type)' : ''),
    seconds: Number(r.seconds.toFixed(1)),
  }));
  console.table(rows);
  for (const { task, wrong } of reports.flat()) for (const text of wrong.slice(0, 2)) console.log(task, text);
  if (reports.flat().some((r) => r.wrong.length || r.stillRefused)) process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
