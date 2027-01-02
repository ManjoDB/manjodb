// What the searches that were refused in research/core/report.md §3 would need without
// limits, and what a search for one path costs from one end and from both. It uses no
// database: the edges lie in flat arrays, and are counted as the engine counts them.
//
//   node --max-old-space-size=4000 research/large-graphs/need.mjs <d1|d2>
import { generate } from '../../bench/datasets/generate.mjs';

const app = process.argv[2];
const MOST_NODES = 1_200_000;
const MOST_EDGES = 10_500_000;

const types = [];
const [typeOf, from, to] = [new Uint8Array(MOST_EDGES), new Uint32Array(MOST_EDGES), new Uint32Array(MOST_EDGES)];
const inProd = new Uint8Array(MOST_EDGES);
const idOf = new Map();
const nodes = {};
let edges = 0;
const number = (type) => (types.includes(type) ? types.indexOf(type) : types.push(type) - 1) + 1;
generate(app, 'medium', (line) => {
  const it = JSON.parse(line);
  if (it.node) {
    idOf.set(it.properties.key, Number(it.node));
    nodes[it.type] = (nodes[it.type] ?? 0) + 1;
  } else if (it.edge) {
    typeOf[edges] = number(it.type);
    from[edges] = Number(it.from);
    to[edges] = Number(it.to);
    if (it.properties?.environment === 'prod') inProd[edges] = 1;
    edges += 1;
  }
});

/** The edges of each node, one node after the other. */
function lists(near, far) {
  const first = new Uint32Array(MOST_NODES + 2);
  for (let e = 0; e < edges; e++) first[near[e] + 1] += 1;
  for (let n = 1; n < first.length; n++) first[n] += first[n - 1];
  const next = first.slice();
  const all = new Uint32Array(edges);
  for (let e = 0; e < edges; e++) all[next[near[e]]++] = e;
  return { first, all, far };
}
const direction = { out: lists(from, to), in: lists(to, from) };
const step = (way, ...names) => ({ ...direction[way], wanted: new Set(names.map(number)) });

/** Calls `visit` with each edge that a step can take from a node, and its other end. */
function hop({ first, all, far, wanted }, node, visit) {
  for (let i = first[node]; i < first[node + 1]; i++) if (wanted.has(typeOf[all[i]])) visit(far[all[i]], all[i]);
}

/** A whole `reach`, or up to `target`. Each node counts once for each position. */
function reach(start, steps, { finish, depth, ends, prod, target }) {
  const began = performance.now();
  const places = steps.length + 1;
  const seen = new Uint8Array(MOST_NODES * places);
  seen[start * places + steps.length - 1] = 1;
  const found = new Array(places).fill(0);
  let [open, examined, hops] = [[start], 0, null];
  for (let d = 1; d <= depth && open.length && hops === null; d++) {
    const place = (d - 1) % steps.length;
    const next = [];
    for (const [way, at] of [[steps[place], place], ...(finish && place === 0 ? [[finish, steps.length]] : [])]) {
      for (const node of open) {
        hop(way, node, (other, edge) => {
          examined += 1;
          if ((prod && !inProd[edge]) || seen[other * places + at]) return;
          seen[other * places + at] = 1;
          found[at] += 1;
          if (at < steps.length) next.push(other);
          if (other === target) hops = d;
        });
      }
    }
    open = next;
  }
  const results = found.reduce((sum, n, at) => sum + (!ends || ends.includes(at) ? n : 0), 0);
  return { examined, results, hops, ms: Math.round(performance.now() - began) };
}

/** One path from a dataset down to a dashboard, always with a whole level of the cheaper side next. */
function fromBothEnds(start, target) {
  const [reads, writes] = [step('in', 'READS'), step('out', 'WRITES')];
  const [writtenBy, readsFrom] = [step('in', 'WRITES'), step('out', 'READS')];
  let examined = 0;
  const level = (open, way, seen, depth) => {
    const next = [];
    for (const node of open) {
      hop(way, node, (other) => {
        examined += 1;
        if (!seen.has(other)) next.push(other) && seen.set(other, depth);
      });
    }
    return next;
  };
  const cost = (open, way) => open.reduce((sum, node) => (hop(way, node, () => (sum += 1)), sum), 0);
  const [down, up] = [new Map([[start, 0]]), new Map()];
  let [lower, fromStart] = [[start], 0];
  let [upper, fromTarget] = [level([target], step('out', 'USES'), up, 1), 1];
  for (;;) {
    const [small, large] = down.size < up.size ? [down, up] : [up, down];
    let least = Infinity;
    for (const [node, hops] of small) if (large.has(node)) least = Math.min(least, hops + large.get(node));
    if (least <= fromStart + fromTarget) return { examined, hops: least };
    if (!lower.length || !upper.length || fromStart + fromTarget >= 21) return { examined, hops: null };
    const nextDown = fromStart % 2 === 0 ? reads : writes;
    const nextUp = fromTarget % 2 === 1 ? writtenBy : readsFrom;
    if (cost(lower, nextDown) <= cost(upper, nextUp)) lower = level(lower, nextDown, down, ++fromStart);
    else upper = level(upper, nextUp, up, ++fromTarget);
  }
}

const key = (kind, n) => `${kind}-${String(n).padStart(7, '0')}`;
console.log(`${app}: ${JSON.stringify(nodes)}, ${edges} edges`);
const show = (task, start, { examined, results, ms }) =>
  console.log(`${task.padEnd(18)}${start}  ${String(examined).padStart(8)} edges  ${String(results).padStart(6)} results  ${String(ms).padStart(5)} ms`);

if (app === 'd1') {
  const [consumers, owners] = [step('in', 'DEPENDS_ON'), step('in', 'OWNS')];
  for (const n of [0, 100, 700, 5000]) {
    const id = idOf.get(key('svc', n));
    show('D1-06, 07, 09', key('svc', n), reach(id, [consumers], { depth: 6 }));
    show('D1-08', key('svc', n), reach(id, [consumers], { depth: 7, finish: owners, ends: [1] }));
    show('D1-10', key('svc', n), reach(id, [consumers], { depth: 6, prod: true }));
  }
  for (const n of [400000, 900000]) show('D1-11', key('svc', n), reach(idOf.get(key('svc', n)), [step('out', 'DEPENDS_ON')], { depth: 6 }));
} else {
  const lineage = [step('in', 'READS'), step('out', 'WRITES')];
  const finish = step('in', 'USES');
  for (const n of [0, 300, 20000, 100000, 200000, 294900]) {
    show('D2-03', key('data', n), reach(idOf.get(key('data', n)), lineage, { depth: 21, finish }));
  }
  const sources = [step('out', 'USES', 'READS'), step('in', 'WRITES')];
  for (const n of [0, 70000, 149999]) show('D2-05', key('dash', n), reach(idOf.get(key('dash', n)), sources, { depth: 21, ends: [0] }));

  const ask = (a, b) => [
    reach(idOf.get(a), lineage, { depth: 21, finish, target: idOf.get(b) }),
    fromBothEnds(idOf.get(a), idOf.get(b)),
  ];
  for (const [a, b] of [[0, 0], [300, 70000], [200000, 500], [294900, 149999]]) {
    const [one, both] = ask(key('data', a), key('dash', b));
    console.log(`D2-04  ${key('data', a)} to ${key('dash', b)}: ${one.hops} hops, ${one.examined} edges from one end, ${both.examined} from both`);
  }
  const pairs = Array.from({ length: 200 }, (_, n) => ask(key('data', (n * 7919) % 300_000), key('dash', (n * 104_729) % 150_000)));
  console.log(`200 other pairs: ${pairs.filter(([a, b]) => a.hops === b.hops).length} with the same length, ${pairs.filter(([a]) => a.hops === null).length} without a path`);
  console.log(`  lengths: ${pairs.map(([a]) => a.hops ?? 'none').join(' ')}`);
  for (const [side, name] of ['from one end', 'from both'].entries()) {
    const all = pairs.map((pair) => pair[side].examined).sort((a, b) => a - b);
    const over = (most) => all.filter((n) => n > most).length;
    console.log(`  ${name}: median ${all[100]}, p95 ${all[190]}, most ${all[199]} edges; ${over(100_000)} over 100,000, ${over(2_000_000)} over 2 million`);
  }
}
