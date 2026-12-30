// Runs the reference tasks in MQL and compares every answer with expected.mjs.
//
//   node bench/tasks/check.mjs [adversarial|small] [--release] [--tools]
//
// A task that a budget refuses is run again with larger budgets, and both
// outcomes are reported. With `--tools` the questions go through the tools for
// agents, to the engine, and nothing has larger budgets.
import { execFile, spawn } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { promisify } from 'node:util';

import { write } from '../datasets/generate.mjs';
import { chains, expected, inputs, load } from './expected.mjs';
import { tasks } from './mql.mjs';
import { openTools } from './tools.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));

export const LARGER = ['--records', '200000', '--edges', '2000000', '--seconds', '20'];
/** An answer that takes longer than this to fetch counts as refused. */
const PATIENCE = 20_000;

class Refused extends Error {}

/** One evaluator process on one fixture. */
function open(program, fixture, limits) {
  const child = spawn(program, [fixture, ...limits], { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const db = { requests: 0 };
  const ask = async (request) => {
    child.stdin.write(JSON.stringify(request) + '\n');
    const { value, done } = await lines.next();
    if (done) throw new Error('the evaluator stopped');
    const response = JSON.parse(value);
    if (!response.error) return response;
    const { name, message } = response.error;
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
        if (performance.now() - began > PATIENCE) throw new Refused(`more than ${rows.length} rows`);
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
  const extra = found.filter((row) => !right.includes(row));
  const missing = right.filter((row) => !found.includes(row));
  return `${JSON.stringify(input)}: ${found.length} rows, not ${right.length}; extra ${extra.slice(0, 2)}; missing ${missing.slice(0, 2)}`;
}

/** Runs one application's tasks on one dataset. */
export async function check(app, scale, { release = false, tools = false } = {}) {
  const profile = release ? ['--release'] : [];
  const what = tools ? ['-p', 'manjo'] : ['-p', 'manjo-ref', '--example', 'ask'];
  await promisify(execFile)('cargo', ['build', '-q', ...what, ...profile], { cwd: root });
  const file = process.platform === 'win32' ? '.exe' : '';
  const target = join(root, 'target', release ? 'release' : 'debug');
  const program = tools ? join(target, `manjo${file}`) : join(target, 'examples', `ask${file}`);
  const folder = mkdtempSync(join(tmpdir(), 'manjo-tasks-'));
  const opened = [];
  try {
    write(app, scale, folder);
    const g = load(app, scale);
    const database = join(folder, 'database');
    if (tools) await promisify(execFile)(program, ['load', folder, '--data-dir', database]);
    const start = async (limits) => {
      const db = tools ? await openTools(program, database, Refused) : open(program, folder, limits);
      opened.push(db);
      return db;
    };
    const usual = await start([]);
    let larger;
    const report = [];
    for (const [task, { run, client = [], wholeType = false }] of Object.entries(tasks)) {
      if (!task.startsWith(app.toUpperCase())) continue;
      const result = { task, inputs: inputs[task][scale].length, client, wholeType, wrong: [], refused: 0, stillRefused: 0, requests: new Set(), seconds: 0 };
      const attempt = async (db, input) => {
        const before = db.requests;
        const began = performance.now();
        const answer = await run(db, input);
        result.seconds = Math.max(result.seconds, (performance.now() - began) / 1000);
        result.requests.add(db.requests - before);
        const difference = compare(g, task, input, answer);
        if (difference) result.wrong.push(difference);
      };
      for (const input of inputs[task][scale]) {
        try {
          await attempt(usual, input);
        } catch (error) {
          if (!(error instanceof Refused)) throw new Error(`${task} ${JSON.stringify(input)}: ${error.message}`);
          result.refused += 1;
          if (tools) {
            result.stillRefused += 1;
            continue;
          }
          try {
            await attempt((larger ??= await start(LARGER)), input);
          } catch (again) {
            if (!(again instanceof Refused)) throw again;
            result.stillRefused += 1;
          }
        }
      }
      report.push(result);
    }
    return report;
  } finally {
    for (const db of opened) db.close();
    rmSync(folder, { recursive: true, maxRetries: 10, retryDelay: 200 });
  }
}

async function main(argv) {
  const release = argv.includes('--release');
  const tools = argv.includes('--tools');
  const scale = argv.find((arg) => !arg.startsWith('--')) ?? 'adversarial';
  const reports = await Promise.all(['d1', 'd2'].map((app) => check(app, scale, { release, tools })));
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
