// What a server costs, and what it does when many ask for a lot (M5 plan, T6 and §5).
//
//   cargo build --release -p manjo -p manjo-engine --example ask-engine --bin manjo
//   node bench/datasets/generate.mjs d1 100000 --out <data>
//   target/release/manjo load <data> --data-dir <folder>
//   target/release/manjo token create load --role writer --data-dir <folder> > <token-file>
//   node bench/server/load.mjs <folder> <token-file>
import { execFileSync, spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { Agent, request } from 'node:http';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const [folder, tokenFile] = process.argv.slice(2);
const token = readFileSync(tokenFile, 'utf8').trim();
const exe = process.platform === 'win32' ? '.exe' : '';
const program = (name) => fileURLToPath(new URL(`../../target/release/${name}${exe}`, import.meta.url));
const key = (n) => `svc-${String(n).padStart(7, '0')}`;
const at = (list, part) => list.toSorted((a, b) => a - b)[Math.floor((list.length - 1) * part)];
const shown = (list) => `median ${at(list, 0.5).toFixed(2)} ms, p99 ${at(list, 0.99).toFixed(2)} ms, slowest ${at(list, 1).toFixed(0)} ms`;

const lookup = (n) => ({ query: 'find s: Service\nwhere s.key = $key\nshow s.name, s.tier', params: { key: key(1000 + ((n * 7919) % 80_000)) } });
const count = (n) => ({ start: { type: 'Service', key: 'key', value: key(n) }, steps: [{ direction: 'in', types: ['DEPENDS_ON'] }], max_depth: 32, nearest: 10 });

/** The same lookups without a server, through a pipe. */
async function engine() {
  const child = spawn(program('examples/ask-engine'), [folder], { stdio: ['pipe', 'pipe', 'inherit'] });
  const closed = new Promise((end) => child.once('exit', end));
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const times = [];
  for (let n = 0; n < 6000; n++) {
    const began = performance.now();
    child.stdin.write(`${JSON.stringify(lookup(n))}\n`);
    await lines.next();
    if (n >= 1000) times.push(performance.now() - began);
  }
  child.stdin.end();
  await closed;
  return times;
}

const server = spawn(program('manjo'), ['serve', '--data-dir', folder, '--port', '0'], { stdio: ['ignore', 'ignore', 'pipe'] });
const log = createInterface({ input: server.stderr });
const port = await new Promise((found) => log.once('line', (line) => found(Number(line.split(':').pop()))));
log.on('line', () => {});
const agent = new Agent({ keepAlive: true, maxSockets: 500 });
function ask(path, body) {
  return new Promise((answered, failed) => {
    const began = performance.now();
    const headers = { authorization: `Bearer ${token}`, 'content-type': 'application/json' };
    const sent = request({ host: '127.0.0.1', port, path, method: 'POST', headers, agent }, (response) => {
      let text = '';
      response.on('data', (part) => (text += part)).on('end', () => answered({ ms: performance.now() - began, status: response.statusCode, body: JSON.parse(text) }));
    });
    sent.on('error', failed).end(JSON.stringify(body));
  });
}
const query = (n) => ({ mql: lookup(n).query, params: lookup(n).params });
/** The most memory it has had, in MB. */
function peak() {
  if (process.platform === 'win32') {
    return Math.round(Number(execFileSync('powershell', ['-NoProfile', '-Command', `(Get-Process -Id ${server.pid}).PeakWorkingSet64`], { encoding: 'utf8' })) / 1e6);
  }
  return Math.round(Number(readFileSync(`/proc/${server.pid}/status`, 'utf8').match(/VmHWM:\s+(\d+)/)[1]) / 1e3);
}

try {
  let times = [];
  for (let n = 0; n < 6000; n++) times.push((await ask('/v1/query', query(n))).ms);
  console.log(`one lookup after the other, through the server: ${shown(times.slice(1000))}`);
  let began = performance.now();
  times = [];
  await Promise.all(Array.from({ length: 12 }, async (_, c) => {
    for (let n = 0; n < 2000; n++) times.push((await ask('/v1/query', query(c * 2000 + n))).ms);
  }));
  console.log(`12 clients at once: ${Math.round(24_000 / ((performance.now() - began) / 1000))} lookups a second, ${shown(times)}`);
  const one = await ask('/v1/paths/reach', count(0));
  console.log(`one large count: ${one.body.total} results, ${one.body.meta.examined_edges} edges, ${Math.round(one.ms)} ms; most memory so far ${peak()} MB`);

  for (const clients of [16, 60, 200]) {
    began = performance.now();
    const quick = [];
    let done = false;
    const beside = (async () => {
      for (let n = 0; !done; n++) {
        quick.push(await ask('/v1/query', query(n)));
        await new Promise((next) => setTimeout(next, 20));
      }
    })();
    const all = await Promise.all(Array.from({ length: clients }, (_, n) => ask('/v1/paths/reach', count(n))));
    done = true;
    await beside;
    const names = {};
    for (const { status, body } of all) names[body.error?.name ?? status] = (names[body.error?.name ?? status] ?? 0) + 1;
    const fine = quick.filter(({ status }) => status === 200).map(({ ms }) => ms);
    const refused = quick.length - fine.length;
    console.log(`${clients} large counts at once: ${JSON.stringify(names)} in ${Math.round(performance.now() - began)} ms, slowest ${Math.round(at(all.map(({ ms }) => ms), 1))} ms; most memory ${peak()} MB`);
    console.log(`  lookups beside them: ${fine.length} answered${fine.length ? `, ${shown(fine)}` : ''}; ${refused} refused`);
  }
} finally {
  agent.destroy();
  server.kill();
  await new Promise((end) => server.once('exit', end));
}
console.log(`the same lookups without a server: ${shown(await engine())}`);
