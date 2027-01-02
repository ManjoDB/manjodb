// Counts what is reached with `nearest`, for the starts of need.mjs, and says how long
// it takes: with the usual limits, and with a limit that lets every search finish.
//
//   cargo build --release -p manjo-engine --example ask-engine
//   node research/large-graphs/count.mjs <d1|d2> <folder of a database with that medium set>
import { spawn } from 'node:child_process';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const [app, database] = process.argv.slice(2);
const program = fileURLToPath(new URL(`../../target/release/examples/ask-engine${process.platform === 'win32' ? '.exe' : ''}`, import.meta.url));
const key = (kind, n) => `${kind}-${String(n).padStart(7, '0')}`;
const step = (direction, ...types) => ({ direction, types });
const start = (type, value) => ({ type, key: 'key', value });

const consumers = (n, more = {}) => ({ start: start('Service', key('svc', n)), steps: [step('in', 'DEPENDS_ON')], max_depth: 6, ...more });
const requests = {
  d1: () =>
    [0, 100, 700, 5000].flatMap((n) => [
      ['services affected (D1-09)', key('svc', n), consumers(n)],
      ['teams to tell (D1-08)', key('svc', n), consumers(n, { max_depth: 7, finish: step('in', 'OWNS'), ends_at: ['finish'] })],
      ['only prod (D1-10)', key('svc', n), consumers(n, { steps: [{ ...step('in', 'DEPENDS_ON'), where: 'e.environment = "prod"' }] })],
    ]),
  d2: () => [
    ...[0, 300, 20000, 294900].map((n) => [
      'downstream (D2-03)', key('data', n),
      { start: start('Dataset', key('data', n)), steps: [step('in', 'READS'), step('out', 'WRITES')], finish: step('in', 'USES'), max_depth: 21 },
    ]),
    ...[0, 149999].map((n) => [
      'upstream (D2-05)', key('dash', n),
      { start: start('Dashboard', key('dash', n)), steps: [step('out', 'USES', 'READS'), step('in', 'WRITES')], ends_at: [1], max_depth: 21 },
    ]),
  ],
}[app]();

for (const [title, limits] of [
  ['the usual limits: 10 million edges, 10 seconds', []],
  ['20 million edges, 120 seconds', ['--edges', '20000000', '--seconds', '120']],
]) {
  console.log(`${title}`);
  const child = spawn(program, [database, ...limits], { stdio: ['pipe', 'pipe', 'inherit'] });
  const closed = new Promise((end) => child.once('exit', end));
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  for (const [what, from, request] of requests) {
    const times = [];
    let answer;
    for (let n = 0; n < 2; n++) {
      const began = performance.now();
      child.stdin.write(`${JSON.stringify({ reach: { ...request, nearest: 50 } })}\n`);
      answer = JSON.parse((await lines.next()).value);
      times.push(`${Math.round(performance.now() - began)} ms`);
    }
    const found = answer.error
      ? `refused: ${answer.error.message.replace(/^.*?: /, '').slice(0, 90)}`
      : `${answer.total} results, ${answer.results.length} shown, ${answer.meta.examined_edges} edges`;
    console.log(`  ${what.padEnd(26)} ${from}  ${times.join(', then ').padEnd(24)} ${found}`);
  }
  child.stdin.end();
  await closed;
}
