// Datasets for the two reference applications (plan §3, §23; M2.2).
//
//   node bench/datasets/generate.mjs <d1|d2> <adversarial|small|medium|NODES> [--seed n] [--out folder]
//
// The same arguments give the same bytes on every machine: the generator uses
// only integer arithmetic and multiplication, which are exact everywhere.
// See README.md for what each set holds.
import { createHash } from 'node:crypto';
import { closeSync, copyFileSync, mkdirSync, openSync, readFileSync, renameSync, writeSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { adversarial } from './adversarial.mjs';

const at = (path) => fileURLToPath(new URL(path, import.meta.url));

export const SCHEMAS = {
  d1: at('../../spec/corpus/schemas/d1-dependency-impact.json'),
  d2: at('../../spec/corpus/schemas/d2-data-lineage.json'),
};

/** The SHA-256 of `data.jsonl` for each set, with seed 1. */
export const recorded = JSON.parse(readFileSync(at('checksums.json'), 'utf8'));

const NODES = { small: 10_000, medium: 1_000_000 };
const EDGES_PER_NODE = 10;
const NOW = 1_790_000_000_000;
const MONTH = 30 * 24 * 60 * 60 * 1000;

/** The sfc32 generator: `random()` is a multiple of 2^-32 in [0, 1). */
export function generator(seed) {
  let [a, b, c, d] = [0x9e3779b9, 0x243f6a88, 0xb7e15162, seed | 0];
  const random = () => {
    const t = (((a + b) | 0) + d) | 0;
    d = (d + 1) | 0;
    a = b ^ (b >>> 9);
    b = (c + (c << 3)) | 0;
    c = (c << 21) | (c >>> 11);
    c = (c + t) | 0;
    return (t >>> 0) / 4294967296;
  };
  for (let i = 0; i < 16; i++) random();
  return random;
}

/** Helpers over one generator. */
function dice(seed) {
  const random = generator(seed);
  const below = (n) => Math.floor(random() * n);
  /** Low numbers far more often than high ones: a power law, whose first item is a hub. */
  const popular = (n) => {
    const u = random();
    return Math.floor(u * u * u * n);
  };
  const chance = (p) => random() < p;
  /** Something earlier than `end`: often popular, often recent, and now and then anything. */
  const earlier = (end, all) => {
    const u = random();
    if (u < 0.005) return below(all);
    return u < 0.7 ? popular(end) : end - 1 - below(Math.min(end, 50));
  };
  return { below, popular, chance, earlier, time: () => NOW - below(MONTH) };
}

const number = (n) => String(n).padStart(7, '0');

/** Writes numbered nodes, then numbered edges. */
function writer(emit, nodes, edges) {
  let [node, edge] = [0, 0];
  emit(JSON.stringify({ next_node_id: nodes + 1, next_edge_id: edges + 1 }));
  return {
    node(type, properties) {
      node += 1;
      emit(`{"node":"${node}","type":"${type}","properties":${JSON.stringify(properties)}}`);
    },
    /** `from` and `to` are node IDs. */
    edge(type, from, to, properties) {
      edge += 1;
      const extra = properties ? `,"properties":${JSON.stringify(properties)}` : '';
      emit(`{"edge":"${edge}","type":"${type}","from":"${from}","to":"${to}"${extra}}`);
    },
    edges: () => edge,
  };
}

/** Services that mostly depend on older ones, and the teams that own them. */
function d1(emit, nodes, seed) {
  const { below, popular, chance, earlier, time } = dice(seed);
  const total = nodes * EDGES_PER_NODE;
  const out = writer(emit, nodes, total);
  const teams = nodes / 20;
  const services = nodes - teams;
  for (let i = 0; i < services; i++) {
    const tier = chance(0.8) ? { tier: 1 + below(4) } : {};
    out.node('Service', { key: `svc-${number(i)}`, name: `Service ${i}`, ...tier });
  }
  for (let i = 0; i < teams; i++) out.node('Team', { key: `team-${number(i)}`, name: `Team ${i}` });

  const team = (i) => services + 1 + i;
  for (let service = 1; service <= services; service++) {
    if (chance(0.04)) continue;
    const first = popular(teams);
    out.edge('OWNS', team(first), service);
    if (chance(0.03)) out.edge('OWNS', team((first + 1 + below(teams - 1)) % teams), service);
  }
  const sources = ['manifest', 'tracing', 'manual'];
  let [consumer, dependency] = [1, 0];
  while (out.edges() < total) {
    // A third of the records are more evidence for the pair before.
    if (!chance(0.33)) {
      consumer = 1 + below(services - 1);
      dependency = earlier(consumer, services);
      if (dependency === consumer) dependency = consumer - 1;
    }
    const u = below(10);
    const environment = u < 7 ? 'prod' : u < 9 ? 'staging' : 'dev';
    const properties = { environment, source: sources[below(3)], observed_at_ms: time() };
    out.edge('DEPENDS_ON', consumer + 1, dependency + 1, properties);
  }
}

/** Datasets in the order they were made, and jobs that turn older ones into newer ones. */
function d2(emit, nodes, seed) {
  const { below, popular, chance, earlier, time } = dice(seed);
  const total = nodes * EDGES_PER_NODE;
  const out = writer(emit, nodes, total);
  const [datasets, jobs] = [(nodes * 3) / 10, (nodes * 4) / 10];
  const [runs, dashboards] = [(nodes * 15) / 100, (nodes * 15) / 100];
  for (let i = 0; i < datasets; i++) out.node('Dataset', { key: `data-${number(i)}` });
  for (let i = 0; i < jobs; i++) out.node('Job', { key: `job-${number(i)}`, name: `Job ${i}` });
  for (let i = 0; i < runs; i++) {
    const u = below(20);
    const status = u < 17 ? 'succeeded' : u < 19 ? 'failed' : 'running';
    out.node('Run', { key: `run-${number(i)}`, status, started_at_ms: time() });
  }
  for (let i = 0; i < dashboards; i++) out.node('Dashboard', { key: `dash-${number(i)}`, name: `Dashboard ${i}` });
  const job = (i) => datasets + 1 + i;
  const run = (i) => datasets + jobs + 1 + i;
  const dashboard = (i) => datasets + jobs + runs + 1 + i;

  // The first datasets come from outside, so no job writes them.
  const outside = datasets / 20;
  const output = (i) => outside + Math.floor((i * (datasets - outside)) / jobs);
  for (let i = 0; i < jobs; i++) {
    out.edge('WRITES', job(i), output(i) + 1);
    if (chance(0.3)) out.edge('WRITES', job(i), Math.min(datasets - 1, output(i) + 1 + below(20)) + 1);
  }
  for (let i = 0; i < runs; i++) out.edge('EXECUTES', run(i), job(below(jobs)));

  // One dataset in 50 is out of use: nothing reads it.
  const inUse = (i) => (i % 50 === 49 ? i - 1 : i);
  const uses = dashboards * 10;
  for (let i = 0; i < uses; i++) {
    // Dashboards prefer the newest datasets.
    out.edge('USES', dashboard(below(dashboards)), inUse(datasets - 1 - popular(datasets)) + 1);
  }
  while (out.edges() < total) {
    const reader = below(jobs);
    out.edge('READS', job(reader), inUse(earlier(output(reader), datasets)) + 1);
  }
}

/**
 * Calls `emit` with each line of a dataset, and returns the SHA-256 of the file
 * they make. `scale` is a name or a number of nodes that is a multiple of 100.
 */
export function generate(app, scale, emit, { seed = 1 } = {}) {
  const hash = createHash('sha256');
  let pending = [];
  const flush = () => {
    hash.update(pending.join(''));
    pending = [];
  };
  const both = (line) => {
    emit(line);
    pending.push(line, '\n');
    if (pending.length > 20_000) flush();
  };
  if (scale === 'adversarial') {
    adversarial[app](both);
  } else {
    const nodes = NODES[scale] ?? Number(scale);
    if (!Number.isSafeInteger(nodes) || nodes < 1000 || nodes > 1_000_000 || nodes % 100 !== 0) {
      throw new Error('a scale is adversarial, small, medium, or a multiple of 100 from 1,000 to 1,000,000');
    }
    ({ d1, d2 })[app](both, nodes, seed);
  }
  flush();
  return hash.digest('hex');
}

/** Writes a folder that `manjo run --fixture` takes. Returns the checksum. */
export function write(app, scale, folder, options) {
  mkdirSync(folder, { recursive: true });
  const target = join(folder, 'data.jsonl');
  const file = openSync(`${target}.part`, 'w');
  let pending = [];
  const flush = () => {
    writeSync(file, pending.join(''));
    pending = [];
  };
  const checksum = generate(app, scale, (line) => {
    pending.push(line, '\n');
    if (pending.length > 20_000) flush();
  }, options);
  flush();
  closeSync(file);
  // Only a whole file gets the name.
  renameSync(`${target}.part`, target);
  copyFileSync(SCHEMAS[app], join(folder, 'schema.json'));
  return checksum;
}

function main(argv) {
  const [app, scale, ...rest] = argv;
  const options = { seed: 1, out: null };
  for (let i = 0; i < rest.length; i += 2) {
    const value = rest[i + 1];
    if (rest[i] === '--seed' && /^\d{1,9}$/.test(value)) options.seed = Number(value);
    else if (rest[i] === '--out' && value) options.out = value;
    else throw new Error(`unexpected ${rest[i]}`);
  }
  if (!(app in SCHEMAS) || !scale) {
    throw new Error('usage: generate.mjs <d1|d2> <adversarial|small|medium|NODES> [--seed n] [--out folder]');
  }
  const seeded = options.seed === 1 ? '' : `-seed${options.seed}`;
  const folder = options.out ?? at(`../../target/datasets/${app}-${scale}${seeded}`);
  const checksum = write(app, scale, folder, options);
  console.log(`${checksum}  ${folder}`);
  const expected = scale === 'adversarial' || options.seed === 1 ? recorded[app][scale] : undefined;
  if (expected && expected !== checksum) throw new Error(`this is not the recorded dataset ${expected}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }
}
