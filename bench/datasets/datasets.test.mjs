// node --test bench/datasets/
import { strict as assert } from 'node:assert';
import { execFile } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

import { SCHEMAS, generate, recorded, write } from './generate.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
const run = promisify(execFile);

/** A dataset as a graph, checked against its schema on the way in. */
function graph(app, scale, options) {
  const schema = JSON.parse(readFileSync(SCHEMAS[app], 'utf8'));
  const nodes = new Map();
  const edges = [];
  const unique = new Set();
  let counters;
  generate(app, scale, (line) => {
    const item = JSON.parse(line);
    if (!counters) return void (counters = item);
    const kind = item.node ? 'node' : 'edge';
    const type = (item.node ? schema.nodeTypes : schema.relationshipTypes)[item.type];
    const properties = item.properties ?? {};
    for (const [name, value] of Object.entries(properties)) {
      const declared = type.properties[name];
      assert.equal(typeof value === 'number' || value.$int ? 'int' : typeof value, declared.kind, line);
      if (!declared.unique) continue;
      const key = `${item.type}.${name}=${value}`;
      assert.ok(!unique.has(key), `${key} repeats`);
      unique.add(key);
    }
    for (const [name, declared] of Object.entries(type.properties ?? {})) {
      assert.ok(declared.optional || name in properties, `${name} is missing: ${line}`);
    }
    if (kind === 'node') {
      assert.equal(item.node, String(nodes.size + 1), 'IDs have no gaps');
      nodes.set(item.node, { type: item.type, ...properties });
    } else {
      assert.equal(item.edge, String(edges.length + 1), 'IDs have no gaps');
      const pair = { from: nodes.get(item.from)?.type, to: nodes.get(item.to)?.type };
      assert.ok(type.endpoints.some((p) => p.from === pair.from && p.to === pair.to), line);
      edges.push({ type: item.type, from: item.from, to: item.to, ...properties });
    }
  }, options);
  assert.deepEqual(counters, { next_node_id: nodes.size + 1, next_edge_id: edges.length + 1 });
  const ofType = (type) => edges.filter((edge) => edge.type === type);
  return { nodes, edges, ofType, count: (type) => [...nodes.values()].filter((n) => n.type === type).length };
}

const tally = (items) => items.reduce((counts, item) => counts.set(item, (counts.get(item) ?? 0) + 1), new Map());
const most = (items) => Math.max(...tally(items).values());

/** Whether following pairs ever comes back to where it was. */
function hasCycle(pairs) {
  const next = Map.groupBy(pairs, ([from]) => from);
  const incoming = tally(pairs.map(([, to]) => to));
  const ready = [...next.keys()].filter((node) => !incoming.has(node));
  let left = pairs.length;
  while (ready.length) {
    for (const [, to] of next.get(ready.pop()) ?? []) {
      left -= 1;
      incoming.set(to, incoming.get(to) - 1);
      if (incoming.get(to) === 0) ready.push(to);
    }
  }
  return left > 0;
}

test('a seed always gives the same bytes, and another seed others', () => {
  for (const app of ['d1', 'd2']) {
    for (const scale of ['adversarial', 'small']) {
      assert.equal(generate(app, scale, () => {}), recorded[app][scale], `${app} ${scale}`);
    }
    assert.notEqual(generate(app, 'small', () => {}, { seed: 2 }), recorded[app].small);
    assert.match(recorded[app].medium, /^[0-9a-f]{64}$/);
  }
});

test('small D1 has the size and shape the plan asks for', () => {
  const { nodes, edges, ofType, count } = graph('d1', 'small');
  assert.deepEqual([nodes.size, edges.length], [10_000, 100_000]);
  const depends = ofType('DEPENDS_ON');
  assert.ok(most(depends.map((e) => e.to)) > 1_000, 'a hub');
  const degrees = [...tally(depends.map((e) => e.to)).values()].sort((a, b) => a - b);
  assert.ok(degrees[degrees.length >> 1] < 20, 'most services have few consumers');
  assert.ok(most(depends.map((e) => `${e.from}>${e.to}`)) > 2, 'parallel evidence');
  assert.ok(hasCycle(depends.map((e) => [e.from, e.to])), 'cycles');
  assert.ok(!depends.some((e) => e.from === e.to), 'no service depends on itself');
  const owners = tally(ofType('OWNS').map((e) => e.to));
  assert.ok(owners.size < count('Service'), 'some services have no owner');
  assert.equal(Math.max(...owners.values()), 2, 'and some have two');
  assert.deepEqual([...new Set(depends.map((e) => e.environment))].sort(), ['dev', 'prod', 'staging']);
});

test('small D2 has the size and shape the plan asks for', () => {
  const { nodes, edges, ofType, count } = graph('d2', 'small');
  assert.deepEqual([nodes.size, edges.length], [10_000, 100_000]);
  assert.ok(most(ofType('READS').map((e) => e.to)) > 1_000, 'a hub');
  const written = tally(ofType('WRITES').map((e) => e.to));
  assert.ok(written.size < count('Dataset'), 'some datasets are written by no job');
  assert.ok(Math.max(...written.values()) > 1, 'and some by several');
  const used = new Set([...ofType('READS'), ...ofType('USES')].map((e) => e.to));
  assert.ok(used.size < count('Dataset'), 'some datasets are not used');
  assert.equal(new Set(ofType('WRITES').map((e) => e.from)).size, count('Job'), 'every job writes');
  const runs = tally(ofType('EXECUTES').map((e) => e.from));
  assert.equal(runs.size, count('Run'), 'every run has a job');
  assert.equal(Math.max(...runs.values()), 1, 'and only one');
  const flow = [...ofType('READS').map((e) => [e.to, e.from]), ...ofType('WRITES').map((e) => [e.from, e.to])];
  assert.ok(hasCycle(flow), 'data flows in a cycle somewhere');
});

test('the adversarial sets hold the cases their README lists', () => {
  const d1 = graph('d1', 'adversarial');
  const key = (g) => (edge) => [g.nodes.get(edge.from).key, g.nodes.get(edge.to).key].join('>');
  const pairs = tally(d1.ofType('DEPENDS_ON').map(key(d1)));
  assert.equal(pairs.get('chain-01>chain-00'), 1);
  assert.equal(pairs.get('chain-40>chain-39'), 1);
  assert.equal(pairs.get('self>self'), 1);
  assert.ok(pairs.has('pair-a>pair-b') && pairs.has('pair-b>pair-a'));
  assert.equal(pairs.get('parallel-a>parallel-b'), 200);
  assert.equal([...pairs.keys()].filter((k) => k.endsWith('>hub')).length, 5_000);
  assert.equal([...pairs.keys()].filter((k) => k.startsWith('ladder-')).length, 20 * 4);
  const keys = [...d1.nodes.values()].map((n) => n.key);
  assert.ok(keys.includes('caf\u00e9') && keys.includes('cafe\u0301'), 'two spellings stay two keys');
  assert.ok(keys.some((k) => Buffer.byteLength(k) === 478), 'the longest key an index takes');
  const d2 = graph('d2', 'adversarial');
  const flows = tally(d2.edges.map((e) => `${e.type} ${key(d2)(e)}`));
  assert.ok(flows.has('READS stage-17>chain-16') && flows.has('WRITES stage-17>chain-17'));
  assert.ok(flows.has('READS loop>loop') && flows.has('WRITES loop>loop'));
  assert.equal(flows.get('READS repeat>source'), 2);
});

test('the evaluator loads every set', { timeout: 240_000 }, async () => {
  const folder = mkdtempSync(join(tmpdir(), 'manjo-data-'));
  try {
    const query = join(folder, 'first.manjoql');
    writeFileSync(query, 'find t: Team\nshow t.key\ntake 1\n');
    writeFileSync(join(folder, 'job.manjoql'), 'find j: Job\nshow j.key\ntake 1\n');
    await run('cargo', ['build', '-q', '-p', 'manjo'], { cwd: root });
    const manjo = join(root, 'target/debug', process.platform === 'win32' ? 'manjo.exe' : 'manjo');
    await Promise.all(
      ['d1', 'd2'].flatMap((app) =>
        ['adversarial', 'small'].map(async (scale) => {
          const fixture = join(folder, `${app}-${scale}`);
          write(app, scale, fixture);
          const document = app === 'd1' ? query : join(folder, 'job.manjoql');
          const { stdout } = await run(manjo, ['run', document, '--fixture', fixture, '--format', 'json']);
          assert.equal(JSON.parse(stdout).rows.length, 1, `${app} ${scale}`);
        }),
      ),
    );
  } finally {
    rmSync(folder, { recursive: true });
  }
});
