// Asks the engine for the 200 paths of need.mjs, with its usual limits, and compares
// their lengths with raw/d2.txt.
//
//   cargo build --release -p manjo-engine --example ask-engine
//   node research/large-graphs/ask.mjs <folder of a database with the medium d2 set>
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

const program = new URL(`../../target/release/examples/ask-engine${process.platform === 'win32' ? '.exe' : ''}`, import.meta.url);
const child = spawn(fileURLToPath(program), [process.argv[2]], { stdio: ['pipe', 'pipe', 'inherit'] });
const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();

const wanted = readFileSync(new URL('raw/d2.txt', import.meta.url), 'utf8').match(/lengths: (.*)/)[1].trim().split(' ');
const key = (kind, n) => `${kind}-${String(n).padStart(7, '0')}`;
const step = (direction, type) => ({ direction, types: [type] });
const place = (type, value) => ({ type, key: 'key', value });

/** Each pair once, one after the other. */
async function round(name) {
  const [times, edges] = [[], []];
  let [same, refused] = [0, 0];
  for (const [n, length] of wanted.entries()) {
    const shortest_path = {
      start: place('Dataset', key('data', (n * 7919) % 300_000)),
      target: place('Dashboard', key('dash', (n * 104_729) % 150_000)),
      steps: [step('in', 'READS'), step('out', 'WRITES')],
      finish: step('in', 'USES'),
      max_depth: 21,
    };
    const began = performance.now();
    child.stdin.write(`${JSON.stringify({ shortest_path })}\n`);
    const answer = JSON.parse((await lines.next()).value);
    times.push(performance.now() - began);
    if (answer.error) {
      refused += 1;
      if (refused === 1) console.log(`  refused: ${answer.error.message}`);
      continue;
    }
    edges.push(Number(answer.meta.examined_edges.$int ?? answer.meta.examined_edges));
    if (String(answer.path?.edges.length ?? 'none') === length) same += 1;
  }
  const at = (list, part) => list.toSorted((a, b) => a - b)[Math.floor((list.length - 1) * part)] ?? 0;
  console.log(
    `${name}: ${same} of ${wanted.length} with the right length, ${refused} refused; edges: median ${at(edges, 0.5)}, most ${at(edges, 1)}; ` +
      `time: median ${at(times, 0.5).toFixed(1)} ms, p95 ${at(times, 0.95).toFixed(1)} ms, most ${at(times, 1).toFixed(1)} ms`,
  );
}
await round('first round');
await round('second round');
child.stdin.end();
