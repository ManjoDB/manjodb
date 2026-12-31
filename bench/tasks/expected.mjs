// The right answer to each reference task, worked out from the data alone.
//
// This uses no query language and no database, so that a query cannot confirm
// itself. It favors being obviously right over being fast. README.md says how
// each unclear word in a question was read; every implementation follows that.
import { generate } from '../datasets/generate.mjs';

const D1_STEPS = 6;
const D2_DATASETS = 10;

/** A dataset as maps. Edges are found by their type and either end. */
export function load(app, scale) {
  const nodes = new Map();
  const edges = new Map();
  const byKey = new Map();
  const ends = new Map();
  const put = (key, edge) => (ends.has(key) ? ends.get(key).push(edge) : ends.set(key, [edge]));
  generate(app, scale, (line) => {
    const { node, edge, type, from, to, properties = {} } = JSON.parse(line);
    if (node) {
      nodes.set(node, { id: node, type, ...properties });
      byKey.set(`${type} ${properties.key}`, node);
    } else if (edge) {
      const record = { id: edge, type, from, to, ...properties };
      edges.set(edge, record);
      put(`${type} out ${from}`, record);
      put(`${type} in ${to}`, record);
    }
  });
  const ofType = (type) => [...nodes.values()].filter((node) => node.type === type);
  return {
    nodes,
    edges,
    id: (type, key) => byKey.get(`${type} ${key}`),
    key: (id) => nodes.get(id).key,
    ofType,
    edgesOf: (type) => [...edges.values()].filter((edge) => edge.type === type),
    out: (type, id) => ends.get(`${type} out ${id}`) ?? [],
    in: (type, id) => ends.get(`${type} in ${id}`) ?? [],
  };
}

const unique = (rows) => [...new Map(rows.map((row) => [JSON.stringify(row), row])).values()];

/** Everything within `most` rounds of `next`, with the number of rounds. */
function spread(start, most, next) {
  const steps = new Map([[start, 0]]);
  let level = [start];
  for (let step = 1; step <= most && level.length; step++) {
    const found = new Set(level.flatMap(next).filter((id) => !steps.has(id)));
    for (const id of found) steps.set(id, step);
    level = [...found];
  }
  return steps;
}

const consumers = (g, id, keep = () => true) => g.in('DEPENDS_ON', id).filter(keep).map((edge) => edge.from);
const dependencies = (g, id) => g.out('DEPENDS_ON', id).map((edge) => edge.to);

/** Other services that depend on this one within 6 steps, as [id, steps]. */
function affected(g, id, keep) {
  const found = spread(id, D1_STEPS, (at) => consumers(g, at, keep));
  found.delete(id);
  return [...found];
}

/** Datasets downstream of these, by how many jobs the data went through. */
function downstream(g, start) {
  const through = (id) => g.in('READS', id).flatMap((r) => g.out('WRITES', r.from)).map((w) => w.to);
  return spread(start, D2_DATASETS, through);
}
/** Datasets that feed this one, the same way. */
function upstream(g, start) {
  const through = (id) => g.in('WRITES', id).flatMap((w) => g.out('READS', w.from)).map((r) => r.to);
  return spread(start, D2_DATASETS, through);
}
const least = (map, key, value) => map.set(key, Math.min(value, map.get(key) ?? Infinity));

/**
 * Checks a chain of edge IDs hop by hop, and returns its length, or a reason.
 * `hops(n)` gives the ways hop n may go, as [type, direction].
 */
function follow(g, start, chain, hops, end) {
  let at = start;
  for (const [n, id] of chain.entries()) {
    const edge = g.edges.get(id);
    const way = edge && hops(n, chain.length).find(([type]) => type === edge.type);
    if (!way) return `edge ${id} does not belong at hop ${n + 1}`;
    const [near, far] = way[1] === 'out' ? [edge.from, edge.to] : [edge.to, edge.from];
    if (near !== at) return `edge ${id} does not go on from node ${at}`;
    at = far;
  }
  return at === end ? chain.length : `the chain ends at node ${at}`;
}

/** What each task must give. A task with `read` turns an answer's chains into lengths first. */
export const expected = {
  'D1-01': (g, { service }) => {
    const found = g.nodes.get(g.id('Service', service));
    return found ? [[found.name, found.tier ?? null]] : [];
  },
  'D1-02': (g, { service }) => {
    const id = g.id('Service', service);
    return unique(consumers(g, id).filter((c) => c !== id).map((c) => [g.key(c)]));
  },
  'D1-03': (g, { service }) =>
    g.in('DEPENDS_ON', g.id('Service', service)).map((e) => [g.key(e.from), e.environment, e.source, e.observed_at_ms]),
  'D1-04': (g, { service }) => {
    const id = g.id('Service', service);
    const others = consumers(g, id).filter((c) => c !== id);
    return unique(others.flatMap((c) => g.in('OWNS', c).map((o) => [g.key(c), g.key(o.from)])));
  },
  'D1-05': (g, { service }) => {
    const id = g.id('Service', service);
    const others = consumers(g, id).filter((c) => c !== id && g.in('OWNS', c).length === 0);
    return unique(others.map((c) => [g.key(c)]));
  },
  'D1-06': (g, { service }) => affected(g, g.id('Service', service)).map(([id, steps]) => [g.key(id), steps]),
  'D1-07': (g, { service }) => affected(g, g.id('Service', service)).map(([id, steps]) => [g.key(id), steps]),
  'D1-08': (g, { service }) => {
    const id = g.id('Service', service);
    const all = [id, ...affected(g, id).map(([other]) => other)];
    return unique(all.flatMap((s) => g.in('OWNS', s).map((o) => [g.key(o.from)])));
  },
  'D1-09': (g, { service }) => [[affected(g, g.id('Service', service)).length]],
  'D1-10': (g, { service }) =>
    affected(g, g.id('Service', service), (e) => e.environment === 'prod').map(([id]) => [g.key(id)]),
  'D1-11': (g, { service }) => {
    const id = g.id('Service', service);
    const found = spread(id, D1_STEPS, (at) => dependencies(g, at));
    found.delete(id);
    return [...found].map(([other, steps]) => [g.key(other), steps]);
  },
  'D1-12': (g, { service, dependency }) => {
    const found = spread(g.id('Service', service), D1_STEPS, (at) => dependencies(g, at));
    const steps = found.get(g.id('Service', dependency));
    return steps === undefined ? [] : [[steps]];
  },
  'D1-13': (g, { service }) => {
    const id = g.id('Service', service);
    let level = new Set([id]);
    for (let step = 1; step <= D1_STEPS; step++) {
      level = new Set([...level].flatMap((at) => dependencies(g, at)));
      if (level.has(id)) return [[step]];
    }
    return [];
  },
  'D1-14': (g, { before }) =>
    g.edgesOf('DEPENDS_ON').filter((e) => e.observed_at_ms < before)
      .map((e) => [g.key(e.from), g.key(e.to), e.source, e.observed_at_ms]),
  'D1-15': (g, { team }) => {
    const id = g.id('Team', team);
    return unique(
      g.out('OWNS', id).flatMap(({ to: service }) =>
        consumers(g, service).flatMap((c) =>
          g.in('OWNS', c).filter((o) => o.from !== id).map((o) => [g.key(c), g.key(service), g.key(o.from)]),
        ),
      ),
    );
  },

  'D2-01': (g, { dataset }) => {
    const id = g.id('Dataset', dataset);
    return unique([
      ...g.in('READS', id).map((e) => ['Job', g.key(e.from)]),
      ...g.in('USES', id).map((e) => ['Dashboard', g.key(e.from)]),
    ]);
  },
  'D2-02': (g, { dataset }) => {
    const stage = (id) => unique(g.in('READS', id).flatMap((r) => g.out('WRITES', r.from)).map((w) => [w.from, w.to]));
    return stage(g.id('Dataset', dataset)).flatMap(([job, middle]) =>
      stage(middle).map(([next, last]) => [job, middle, next, last].map(g.key)),
    );
  },
  'D2-03': (g, { dataset }) => {
    const start = g.id('Dataset', dataset);
    const found = new Map();
    for (const [id, stages] of downstream(g, start)) {
      if (id !== start) found.set(id, stages);
      for (const { from } of g.in('READS', id)) least(found, from, stages + 1);
      for (const { from } of g.in('USES', id)) least(found, from, stages);
    }
    return [...found].map(([id, stages]) => [g.nodes.get(id).type, g.key(id), stages]);
  },
  'D2-04': (g, { dataset, dashboard }) => {
    const found = downstream(g, g.id('Dataset', dataset));
    const stages = g.out('USES', g.id('Dashboard', dashboard)).flatMap((e) => found.get(e.to) ?? []);
    return stages.length ? [[Math.min(...stages) * 2 + 1]] : [];
  },
  'D2-05': (g, { dashboard }) => {
    const used = g.out('USES', g.id('Dashboard', dashboard)).map((e) => e.to);
    return unique(used.flatMap((id) => [...upstream(g, id).keys()]).map((id) => [g.key(id)]));
  },
  'D2-06': (g, { dataset, since }) => {
    const jobs = [...new Set(g.in('WRITES', g.id('Dataset', dataset)).map((e) => e.from))];
    return jobs.flatMap((job) =>
      g.in('EXECUTES', job).map((e) => g.nodes.get(e.from))
        .filter((run) => run.status === 'failed' && run.started_at_ms >= since)
        .map((run) => [g.key(job), run.key, run.started_at_ms]),
    );
  },
  'D2-07': (g, { dataset }) => {
    const jobs = [...new Set(g.in('WRITES', g.id('Dataset', dataset)).map((e) => e.from))];
    return jobs.flatMap((job) => {
      const runs = g.in('EXECUTES', job).map((e) => g.nodes.get(e.from));
      const last = Math.max(...runs.map((run) => run.started_at_ms));
      return runs.filter((run) => run.started_at_ms === last)
        .map((run) => [g.key(job), run.key, run.status, run.started_at_ms]);
    });
  },
  'D2-08': (g, { run }) => {
    const jobs = g.out('EXECUTES', g.id('Run', run)).map((e) => e.to);
    const written = jobs.flatMap((job) => g.out('WRITES', job).map((e) => e.to));
    const doubtful = new Set(written.flatMap((id) => [...downstream(g, id).keys()]));
    return unique([...doubtful].flatMap((id) => g.in('USES', id).map((e) => [g.key(e.from)])));
  },
  'D2-09': (g) =>
    g.ofType('Dataset').flatMap(({ id, key }) => {
      const jobs = [...new Set(g.in('WRITES', id).map((e) => e.from))];
      return jobs.length > 1 ? jobs.map((job) => [key, g.key(job)]) : [];
    }),
  'D2-10': (g) => g.ofType('Dataset').filter(({ id }) => !g.in('WRITES', id).length).map(({ key }) => [key]),
  'D2-11': (g) =>
    g.ofType('Dataset').filter(({ id }) => !g.in('READS', id).length && !g.in('USES', id).length).map(({ key }) => [key]),
  'D2-12': (g) =>
    unique(
      g.edgesOf('WRITES').filter((w) => g.out('READS', w.from).some((r) => r.to === w.to))
        .map((w) => [g.key(w.from), g.key(w.to)]),
    ),
};

const downHops = (n, length) => (n === length - 1 ? [['USES', 'in']] : n % 2 ? [['WRITES', 'out']] : [['READS', 'in']]);

/** How an answer with a chain is turned into the length the task expects. */
export const chains = {
  'D1-07': (g, { service }, [key, chain]) =>
    [key, follow(g, g.id('Service', service), chain, () => [['DEPENDS_ON', 'in']], g.id('Service', key))],
  'D1-12': (g, { service, dependency }, [chain]) =>
    [follow(g, g.id('Service', service), chain, () => [['DEPENDS_ON', 'out']], g.id('Service', dependency))],
  'D1-13': (g, { service }, [chain]) =>
    [follow(g, g.id('Service', service), chain, () => [['DEPENDS_ON', 'out']], g.id('Service', service))],
  'D2-04': (g, { dataset, dashboard }, [chain]) =>
    [follow(g, g.id('Dataset', dataset), chain, downHops, g.id('Dashboard', dashboard))],
};

const range = (from, to) => Array.from({ length: to - from }, (_, i) => from + i);
const pad = (prefix, numbers) => numbers.map((n) => `${prefix}-${String(n).padStart(7, '0')}`);
const each = (name, keys, more) => keys.map((key) => ({ [name]: key, ...more }));

const services = {
  adversarial: ['chain-00', 'chain-20', 'chain-40', 'self', 'pair-a', 'ring-0', 'ladder-00a', 'ladder-10b', 'hub',
    'parallel-b', 'way-start', 'tie-start', 'owned-by-none', 'owned-by-one', 'alone', 'tier-largest', '', "o'brien",
    'caf\u00e9', 'cafe\u0301', 'Payments', 'far-0', 'far-1'],
  small: pad('svc', [0, 1, 7, 50, 1000, 4000, 9000, 9499]),
};
const datasets = {
  adversarial: ['chain-00', 'chain-07', 'chain-17', 'loop', 'ring-0', 'ladder-0a', 'source', 'sink', 'no-writer',
    'three-writers', 'unused', 'untouched', 'shared', '', 'twice-in'],
  small: pad('data', [0, 3, 200, 1000, 2000, 2949, 2999]),
};
const pairs = (names, list) => list.map(([a, b]) => ({ [names[0]]: a, [names[1]]: b }));
const NOW = 1_790_000_000_000;
const DAY = 86_400_000;

const SIZES = { svc: 9500, team: 500, data: 3000, job: 4000, run: 1500, dash: 1500 };
/** The inputs for the small set at a hundred times its size: the same places in it. */
const hundredfold = (input) =>
  Object.fromEntries(Object.entries(input).map(([name, value]) => {
    const [, prefix, digits] = String(value).match(/^([a-z]+)-(\d{7})$/) ?? [];
    if (!prefix) return [name, value];
    const [n, size] = [Number(digits), SIZES[prefix]];
    return [name, pad(prefix, [n === size - 1 ? size * 100 - 1 : n * 100])[0]];
  }));

/** What each task is asked with: `inputs[task][scale]`. */
export const inputs = Object.fromEntries(
  Object.keys(expected).map((task) => {
    const both = (adversarial, small) => [task, { adversarial, small, medium: small.map(hundredfold) }];
    switch (task) {
      case 'D1-12': {
        const chosen = [['chain-06', 'chain-00'], ['chain-07', 'chain-00'], ['chain-00', 'chain-06'], ['tie-end', 'tie-start'],
          ['ladder-05a', 'ladder-00b'], ['pair-a', 'pair-b'], ['alone', 'hub'], ['parallel-a', 'parallel-b']];
        const small = [[9499, 0], [9000, 50], [0, 9000], [4000, 3999], [5000, 1000]].map((pair) => pad('svc', pair));
        return both(pairs(['service', 'dependency'], chosen), pairs(['service', 'dependency'], small));
      }
      case 'D1-13':
        return both(each('service', services.adversarial), each('service', pad('svc', [36, 47, 49, 1000, 9499])));
      case 'D1-14':
        return both([{ before: 0 }, { before: 1 }, { before: 1020 }, { before: 1_000_000 }],
          [{ before: NOW - 29.9 * DAY }, { before: NOW - 29 * DAY }]);
      case 'D1-15':
        return both(each('team', ['one', 'two', 'three', 'idle']), each('team', pad('team', [0, 5, 200, 474])));
      case 'D2-02':
        return both(each('dataset', datasets.adversarial), each('dataset', pad('data', [1000, 2000, 2949])));
      case 'D2-04': {
        const chosen = [['chain-00', 'view-00'], ['chain-00', 'view-10'], ['chain-00', 'view-11'], ['chain-01', 'view-11'],
          ['chain-00', 'view-both'], ['chain-05', 'view-both'], ['loop', 'three'], ['no-writer', 'three'], ['source', 'empty']];
        const small = [[0, 0], [3, 700], [2000, 5], [2999, 1499]].map(([a, b]) => [pad('data', [a])[0], pad('dash', [b])[0]]);
        return both(pairs(['dataset', 'dashboard'], chosen), pairs(['dataset', 'dashboard'], small));
      }
      case 'D2-05':
        return both(each('dashboard', ['view-00', 'view-10', 'view-11', 'view-17', 'view-both', 'three', 'empty', 'shared']),
          each('dashboard', pad('dash', [0, 700, 1499])));
      case 'D2-06':
        return both(['three-writers', 'unused', 'chain-02', 'source'].flatMap((d) => each('dataset', [d], { since: 2000 })
          .concat(each('dataset', [d], { since: -1 }))), each('dataset', pad('data', range(1000, 1010)), { since: NOW - 20 * DAY }));
      case 'D2-07':
        return both(each('dataset', datasets.adversarial), each('dataset', pad('data', range(1000, 1010))));
      case 'D2-08':
        return both(each('run', ['only', 'tie-1', 'odd-status', 'before-1970', 'shared']), each('run', pad('run', [0, 500, 1499])));
      case 'D2-09': case 'D2-10': case 'D2-11': case 'D2-12':
        return both([{}], [{}]);
      default:
        return task.startsWith('D1')
          ? both(each('service', services.adversarial), each('service', services.small))
          : both(each('dataset', datasets.adversarial), each('dataset', datasets.small));
    }
  }),
);
