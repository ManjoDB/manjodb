// Small graphs built by hand to break a wrong implementation. README.md lists
// the cases. Nothing here is random.

/** Collects nodes by key and edges between keys, then writes both in order. */
function builder() {
  const nodes = [];
  const ids = new Map();
  const edges = [];
  const id = (type, key) => {
    const found = ids.get(`${type} ${key}`);
    if (!found) throw new Error(`no ${type} ${key}`);
    return found;
  };
  return {
    node(type, properties) {
      nodes.push({ type, properties });
      ids.set(`${type} ${properties.key}`, nodes.length);
    },
    edge(type, from, to, properties) {
      edges.push({ type, from: String(id(...from)), to: String(id(...to)), ...(properties && { properties }) });
    },
    write(emit) {
      emit(JSON.stringify({ next_node_id: nodes.length + 1, next_edge_id: edges.length + 1 }));
      nodes.forEach((node, i) => emit(JSON.stringify({ node: String(i + 1), ...node })));
      edges.forEach((edge, i) => emit(JSON.stringify({ edge: String(i + 1), ...edge })));
    },
  };
}

const two = (n) => String(n).padStart(2, '0');
const upTo = (n) => Array.from({ length: n }, (_, i) => i);

/** Keys that a careless layer changes, merges, or fails to quote. */
const KEYS = [
  'Payments',
  'payments',
  ' payments ',
  '',
  'null',
  '1',
  '01',
  "o'brien",
  'back\\slash',
  'say "hi"',
  'a,b\nc\td',
  '100%_done',
  '$param',
  'caf\u00e9',
  'cafe\u0301',
  '\u{1f680}',
  '\u05e9\u05dc\u05d5\u05dd',
  // The longest an index takes: 480 bytes with a kind byte and an end mark (RFC-0001 §7).
  'k'.repeat(478),
];

function d1(emit) {
  const graph = builder();
  const service = (key, more) => graph.node('Service', { key, name: `Service ${key}`, ...more });
  const team = (key) => graph.node('Team', { key, name: `Team ${key}` });
  let clock = 1000;
  const depends = (from, to, more) => {
    const evidence = { environment: 'prod', source: 'manifest', observed_at_ms: clock++, ...more };
    graph.edge('DEPENDS_ON', ['Service', from], ['Service', to], evidence);
  };
  const owns = (owner, key) => graph.edge('OWNS', ['Team', owner], ['Service', key]);

  for (const key of ['one', 'two', 'three', 'idle']) team(key);

  // A chain longer than any depth limit.
  for (const i of upTo(41)) service(`chain-${two(i)}`, { tier: 1 });
  for (const i of upTo(40)) depends(`chain-${two(i + 1)}`, `chain-${two(i)}`);

  // Cycles of one, two, and five, and one that a chain leads into.
  for (const key of ['self', 'pair-a', 'pair-b']) service(key);
  depends('self', 'self');
  depends('pair-a', 'pair-b');
  depends('pair-b', 'pair-a');
  for (const i of upTo(5)) service(`ring-${i}`);
  for (const i of upTo(5)) depends(`ring-${i}`, `ring-${(i + 1) % 5}`);
  service('ring-entry');
  depends('ring-entry', 'ring-0');

  // 21 layers of two, each depending on both below: a million paths, 42 services.
  for (const i of upTo(21)) for (const side of 'ab') service(`ladder-${two(i)}${side}`);
  for (const i of upTo(20)) {
    for (const from of 'ab') for (const to of 'ab') depends(`ladder-${two(i + 1)}${from}`, `ladder-${two(i)}${to}`);
  }

  // A hub, whose consumers have consumers of their own only in one case.
  service('hub', { tier: 1 });
  for (const i of upTo(5000)) service(`spoke-${String(i).padStart(4, '0')}`);
  for (const i of upTo(5000)) depends(`spoke-${String(i).padStart(4, '0')}`, 'hub');
  service('spoke-of-spoke');
  depends('spoke-of-spoke', 'spoke-2500');

  // 200 records for one pair.
  service('parallel-a');
  service('parallel-b');
  for (const i of upTo(200)) depends('parallel-a', 'parallel-b', { source: ['manifest', 'tracing', 'manual'][i % 3] });

  // A short way that is not in prod, and a longer one that is.
  for (const key of ['way-start', 'way-middle', 'way-end', 'way-mixed']) service(key);
  depends('way-end', 'way-start', { environment: 'staging' });
  depends('way-middle', 'way-start');
  depends('way-end', 'way-middle');
  depends('way-mixed', 'way-start', { environment: 'dev' });
  depends('way-mixed', 'way-start');

  // Two shortest ways. The one with the later first record has the earlier second.
  for (const key of ['tie-start', 'tie-low', 'tie-high', 'tie-end']) service(key);
  depends('tie-end', 'tie-high');
  depends('tie-low', 'tie-start');
  depends('tie-high', 'tie-start');
  depends('tie-end', 'tie-low');

  // Ownership: none, one, three, and a team with nothing.
  for (const key of ['owned-by-none', 'owned-by-one', 'owned-by-three']) service(key);
  owns('one', 'owned-by-one');
  for (const key of ['three', 'one', 'two']) owns(key, 'owned-by-three');
  depends('owned-by-one', 'owned-by-none');
  depends('owned-by-three', 'owned-by-one');
  owns('two', 'hub');
  owns('one', 'chain-00');
  owns('two', 'chain-01');

  // Values at the edges of what a number can hold, and times that repeat.
  service('tier-zero', { tier: 0 });
  service('tier-negative', { tier: -1 });
  service('tier-safe', { tier: Number.MAX_SAFE_INTEGER });
  service('tier-largest', { tier: { $int: '9223372036854775807' } });
  service('tier-smallest', { tier: { $int: '-9223372036854775808' } });
  depends('tier-zero', 'tier-negative', { observed_at_ms: 0 });
  depends('tier-zero', 'tier-safe', { observed_at_ms: -1 });
  depends('tier-zero', 'tier-largest', { observed_at_ms: 0 });

  // Two services of one name, and one that nothing touches.
  graph.node('Service', { key: 'same-name-1', name: 'Same name' });
  graph.node('Service', { key: 'same-name-2', name: 'Same name' });
  service('alone');
  for (const key of KEYS) service(key);
  for (const key of KEYS.slice(1)) depends(key, KEYS[0]);

  // Owners at exactly six and seven steps, and of a service that depends on itself.
  for (const i of upTo(8)) service(`far-${i}`);
  for (const i of upTo(7)) depends(`far-${i + 1}`, `far-${i}`);
  owns('two', 'far-6');
  owns('three', 'far-7');
  owns('three', 'self');
  // A consumer with no record from prod.
  service('way-staging');
  depends('way-staging', 'way-start', { environment: 'staging' });
  graph.write(emit);
}

function d2(emit) {
  const graph = builder();
  const dataset = (key) => graph.node('Dataset', { key });
  const job = (key) => graph.node('Job', { key, name: `Job ${key}` });
  const dashboard = (key) => graph.node('Dashboard', { key, name: `Dashboard ${key}` });
  const run = (key, of, status, started_at_ms) => {
    graph.node('Run', { key, status, started_at_ms });
    graph.edge('EXECUTES', ['Run', key], ['Job', of]);
  };
  const reads = (from, to) => graph.edge('READS', ['Job', from], ['Dataset', to]);
  const writes = (from, to) => graph.edge('WRITES', ['Job', from], ['Dataset', to]);
  const uses = (from, to) => graph.edge('USES', ['Dashboard', from], ['Dataset', to]);

  // 18 datasets in a row, with a dashboard on most: past 10 stages, and past 32 hops.
  for (const i of upTo(18)) dataset(`chain-${two(i)}`);
  for (const i of upTo(17)) {
    job(`stage-${two(i + 1)}`);
    reads(`stage-${two(i + 1)}`, `chain-${two(i)}`);
    writes(`stage-${two(i + 1)}`, `chain-${two(i + 1)}`);
  }
  for (const i of [0, 1, 9, 10, 11, 15, 16, 17]) {
    dashboard(`view-${two(i)}`);
    uses(`view-${two(i)}`, `chain-${two(i)}`);
  }
  // One dashboard at both ends.
  dashboard('view-both');
  uses('view-both', 'chain-10');
  uses('view-both', 'chain-00');

  // A job that reads what it writes, and three jobs in a ring.
  dataset('loop');
  job('loop');
  reads('loop', 'loop');
  writes('loop', 'loop');
  for (const i of upTo(3)) dataset(`ring-${i}`);
  for (const i of upTo(3)) {
    job(`ring-${i}`);
    reads(`ring-${i}`, `ring-${i}`);
    writes(`ring-${i}`, `ring-${(i + 1) % 3}`);
  }

  // Seven layers of two datasets, joined by two jobs that read and write both.
  for (const i of upTo(7)) for (const side of 'ab') dataset(`ladder-${i}${side}`);
  for (const i of upTo(6)) {
    for (const worker of 'xy') {
      job(`ladder-${i}${worker}`);
      for (const side of 'ab') reads(`ladder-${i}${worker}`, `ladder-${i}${side}`);
      for (const side of 'ab') writes(`ladder-${i}${worker}`, `ladder-${i + 1}${side}`);
    }
  }

  // A dataset with 3,000 readers, one of which reads it twice.
  dataset('source');
  dataset('sink');
  for (const i of upTo(3000)) {
    const key = `reader-${String(i).padStart(4, '0')}`;
    job(key);
    reads(key, 'source');
    writes(key, 'sink');
  }
  job('repeat');
  reads('repeat', 'source');
  reads('repeat', 'source');

  // Written by nobody, by three, and used by nobody; a job and a dashboard with nothing.
  for (const key of ['no-writer', 'three-writers', 'unused', 'untouched']) dataset(key);
  for (const i of upTo(3)) {
    job(`writer-${i}`);
    reads(`writer-${i}`, 'no-writer');
    writes(`writer-${i}`, 'three-writers');
  }
  writes('writer-0', 'unused');
  dashboard('three');
  uses('three', 'three-writers');
  job('no-edges');
  dashboard('empty');

  // Runs: none, one, the latest failed, two at the same moment, and an unknown status.
  run('only', 'writer-0', 'succeeded', 1000);
  run('older', 'writer-1', 'succeeded', 1000);
  run('newer', 'writer-1', 'failed', 2000);
  run('tie-1', 'writer-2', 'failed', 3000);
  run('tie-2', 'writer-2', 'succeeded', 3000);
  run('odd-status', 'stage-01', 'Failed ', 0);
  run('before-1970', 'stage-02', 'failed', -1);
  run('still-going', 'stage-03', 'running', 4000);

  // The same key on every type is four different things.
  dataset('shared');
  job('shared');
  dashboard('shared');
  run('shared', 'shared', 'succeeded', 5000);
  reads('shared', 'shared');
  for (const key of KEYS) dataset(key);
  job('odd-keys');
  for (const key of KEYS) reads('odd-keys', key);

  // Two stages, with the first record made twice.
  for (const key of ['twice-in', 'twice-middle', 'twice-out']) dataset(key);
  for (const key of ['twice-first', 'twice-second']) job(key);
  reads('twice-first', 'twice-in');
  reads('twice-first', 'twice-in');
  writes('twice-first', 'twice-middle');
  reads('twice-second', 'twice-middle');
  writes('twice-second', 'twice-out');
  graph.write(emit);
}

export const adversarial = { d1, d2 };
