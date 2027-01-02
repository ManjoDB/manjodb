// The 24 questions of the agent experiment, their right answers, and the grader.
//
//   node bench/agents/questions.mjs > bench/agents/QUESTIONS.md
//
// The answers come from plain searches over the lists of nodes and edges, with no
// database. `kind` is the kind of research/agent-experiment.md §3. `sql` marks a
// question chosen to suit SQL. The eight with `first` are for step 2, and the rest
// are kept for step 3.
import { pathToFileURL } from 'node:url';

import { world } from './world.mjs';

/** Lookups over one world. */
function open(name) {
  const { nodes, edges } = world(name);
  const byId = new Map(nodes.map((node) => [node.node, node]));
  const byKey = new Map(nodes.map((node) => [node.properties.key, node]));
  const g = {
    nodes,
    edges,
    key: (id) => byId.get(id).properties.key,
    get: (id) => byId.get(id),
    id(key) {
      const node = byKey.get(key);
      if (!node) throw new Error(`no ${key}`);
      return node.node;
    },
    /** The one node whose texts hold these words. */
    called(words) {
      const found = nodes.filter(({ properties: p }) => [p.name, p.old_names, p.about].some((text) => text?.toLowerCase().includes(words)));
      if (found.length !== 1) throw new Error(`${found.length} nodes for ${words}`);
      return found[0].node;
    },
    /** The nodes one hop away. */
    next: (id, type, direction, test = () => true) => {
      const [here, there] = direction === 'out' ? ['from', 'to'] : ['to', 'from'];
      return [...new Set(edges.filter((e) => e.type === type && e[here] === id && test(e)).map((e) => e[there]))];
    },
    /** Every node that is reached, with its number of hops. `steps` repeat in order. */
    reach(start, steps, test) {
      const hops = new Map();
      // The same node can be reached at another step, so both count as seen.
      const seen = new Set([`${start} 0`]);
      for (let front = [start], hop = 1; front.length > 0; hop++) {
        const [type, direction] = steps[(hop - 1) % steps.length];
        const found = [];
        for (const id of front.flatMap((from) => g.next(from, type, direction, test))) {
          const state = `${id} ${hop % steps.length}`;
          if (seen.has(state)) continue;
          seen.add(state);
          found.push(id);
          if (id !== start && !hops.has(id)) hops.set(id, hop);
        }
        front = found;
      }
      return hops;
    },
  };
  return g;
}

const CONSUMERS = [['DEPENDS_ON', 'in']];
export const NEEDS = [['DEPENDS_ON', 'out']];
const DOWNSTREAM = [['READS', 'in'], ['WRITES', 'out']];
const UPSTREAM = [['WRITES', 'in'], ['READS', 'out']];

export const affected = (g, id, test) => [...g.reach(id, CONSUMERS, test).keys()];
export const owners = (g, id) => g.next(id, 'OWNS', 'in');
/** The datasets that are downstream of some, and these too. */
const datasetsAfter = (g, ids) => [...new Set(ids.flatMap((id) => [id, ...g.reach(id, DOWNSTREAM).keys()]))].filter((id) => g.get(id).type === 'Dataset');
export const dashboardsOf = (g, ids) => [...new Set(datasetsAfter(g, ids).flatMap((id) => g.next(id, 'USES', 'in')))];
const runsOf = (g, job) => g.next(job, 'EXECUTES', 'in').map((run) => g.get(run).properties);

/** How many hops a chain of keys has if each follows the one before, or `null`. */
function chain(g, keys, start, end, hopsFrom) {
  if (keys[0] !== start || keys.at(-1) !== end) return null;
  for (let i = 1; i < keys.length; i++) {
    const near = hopsFrom(i - 1, keys.length - 1).flatMap(([type, direction]) => g.next(g.id(keys[i - 1]), type, direction));
    if (!near.some((id) => g.key(id) === keys[i])) return null;
  }
  return keys.length - 1;
}
const serviceHops = () => NEEDS;
const dataHops = (i) => (i % 2 === 0 ? [['READS', 'in'], ['USES', 'in']] : [['WRITES', 'out']]);
const serviceChain = (start, end) => ({
  path: (g, keys) => chain(g, keys, start, end, serviceHops),
  answer: (g) => g.reach(g.id(start), NEEDS).get(g.id(end)),
});
const dataChain = (start, end) => ({
  path: (g, keys) => chain(g, keys, start, end, dataHops),
  answer(g) {
    const hops = g.reach(g.id(start), DOWNSTREAM);
    hops.set(g.id(start), 0);
    return 1 + Math.min(...g.next(g.id(end), 'USES', 'out').map((id) => hops.get(id) ?? Infinity));
  },
});

const since = Date.UTC(2026, 10, 20);

/** `answer` gives IDs, a number, or for a path its number of hops. */
export const questions = [
  { id: 'S01', world: 'services', kind: 'name', first: true, text: 'Some people still call one of our services "Cobalt Gateway". Which services are affected, directly or indirectly, if it fails?', answer: (g) => affected(g, g.called('cobalt')) },
  { id: 'S02', world: 'services', kind: 'name', text: 'An incident note says "Pangolin is down". Which services depend directly on that service?', answer: (g) => g.next(g.called('pangolin'), 'DEPENDS_ON', 'in') },
  { id: 'S03', world: 'services', kind: 'name', text: 'One service decides what is allowed for stored consent. Which services does it need, directly or indirectly?', answer: (g) => [...g.reach(g.id('consent-rules'), NEEDS).keys()] },
  { id: 'S04', world: 'services', kind: 'steps', first: true, text: 'Which services are affected, directly or indirectly, if `ledger-sync` fails?', answer: (g) => affected(g, g.id('ledger-sync')) },
  { id: 'S05', world: 'services', kind: 'steps', text: 'Which teams must be told if `gifts-events` fails? A team must be told if it owns that service or any service that is affected, directly or indirectly.', answer: (g) => { const id = g.id('gifts-events'); return [...new Set([id, ...affected(g, id)].flatMap((s) => owners(g, s)))]; } },
  { id: 'S06', world: 'services', kind: 'steps', text: 'Of the services that are affected, directly or indirectly, if `support-sync` fails, which ones have no owner?', answer: (g) => affected(g, g.id('support-sync')).filter((s) => owners(g, s).length === 0) },
  { id: 'S07', world: 'services', kind: 'steps', sql: true, text: 'How many different services does `exports-rules` need, directly or indirectly?', answer: (g) => g.reach(g.id('exports-rules'), NEEDS).size },
  { id: 'S08', world: 'services', kind: 'path', text: 'Why does `SOURCE` need `TARGET`? Give one shortest chain of services, from the first to the last, both included.', pair: ['services', 'translation-events'] },
  { id: 'S09', world: 'services', kind: 'path', text: 'Why is `SOURCE` affected if `TARGET` fails? Give one shortest chain of services, starting with `SOURCE` and ending with `TARGET`.', pair: ['services', 'wishlist-admin'] },
  { id: 'S10', world: 'services', kind: 'condition', first: true, text: 'Which services are affected, directly or indirectly, if `orders-worker` fails, when only dependency records from the environment `prod` count?', answer: (g) => affected(g, g.id('orders-worker'), (e) => e.properties.environment === 'prod') },
  { id: 'S11', world: 'services', kind: 'condition', sql: true, text: 'Which services have at least four different services that depend directly on them, counting only dependency records from `prod` or `staging`?', answer: (g) => g.nodes.filter((n) => n.type === 'Service' && g.next(n.node, 'DEPENDS_ON', 'in', (e) => e.properties.environment !== 'dev').length >= 4).map((n) => n.node) },
  { id: 'S12', world: 'services', kind: 'none', first: true, text: 'Which services are affected, directly or indirectly, if `payments-ledger` fails?', missing: 'payments-ledger', answer: () => [] },

  { id: 'L01', world: 'lineage', kind: 'name', first: true, text: 'Wrong values were found in the dataset that used to be called "Basalt table". Which dashboards may show wrong data because of it, at any distance downstream?', answer: (g) => dashboardsOf(g, [g.called('basalt')]) },
  { id: 'L02', world: 'lineage', kind: 'name', text: 'The job that older documents call "Quokka job" wrote wrong values. Which datasets may be wrong now, at any distance downstream, including those that it writes itself?', answer: (g) => datasetsAfter(g, g.next(g.called('quokka'), 'WRITES', 'out')) },
  { id: 'L03', world: 'lineage', kind: 'name', text: 'Which dashboards depend, at any distance, on the raw data about goods that buyers send back?', answer: (g) => dashboardsOf(g, [g.id('raw.returns')]) },
  { id: 'L04', world: 'lineage', kind: 'steps', first: true, text: 'Which datasets does the dashboard `DASHBOARD` depend on, at any distance upstream, including those that it uses itself?', dashboard: 0, answer: (g, key) => { const used = g.next(g.id(key), 'USES', 'out'); return [...new Set(used.flatMap((id) => [id, ...g.reach(id, UPSTREAM).keys()]))].filter((id) => g.get(id).type === 'Dataset'); } },
  { id: 'L05', world: 'lineage', kind: 'steps', text: 'Which jobs are downstream of the dataset `raw.campaigns`, at any distance?', answer: (g) => [...g.reach(g.id('raw.campaigns'), DOWNSTREAM).keys()].filter((id) => g.get(id).type === 'Job') },
  { id: 'L06', world: 'lineage', kind: 'steps', text: 'The run `RUN` was given wrong settings. Which dashboards may show wrong data because of what its job writes, at any distance downstream?', run: 'clean-email', answer: (g) => dashboardsOf(g, g.next(g.id('clean-email'), 'WRITES', 'out')) },
  { id: 'L07', world: 'lineage', kind: 'steps', sql: true, text: 'How many different dashboards are downstream of the dataset `raw.translation`, at any distance?', answer: (g) => dashboardsOf(g, [g.id('raw.translation')]).length },
  { id: 'L08', world: 'lineage', kind: 'path', first: true, text: 'How did a change in the dataset `SOURCE` reach the dashboard `TARGET`? Give one shortest chain, from the dataset to the dashboard, with every job and dataset on the way.', pair: ['lineage', 'raw.fraud'] },
  { id: 'L09', world: 'lineage', kind: 'path', text: 'How did a change in the dataset `SOURCE` reach the dashboard `TARGET`? Give one shortest chain, from the dataset to the dashboard, with every job and dataset on the way.', pair: ['lineage', 'raw.media'] },
  { id: 'L10', world: 'lineage', kind: 'condition', text: 'Which jobs had at least one failed run that started on or after 20 November 2026 (UTC) and write a dataset that a dashboard uses directly?', answer: (g) => g.nodes.filter((n) => n.type === 'Job' && runsOf(g, n.node).some((r) => r.status === 'failed' && r.started_at_ms >= since) && g.next(n.node, 'WRITES', 'out').some((d) => g.next(d, 'USES', 'in').length > 0)).map((n) => n.node) },
  { id: 'L11', world: 'lineage', kind: 'condition', first: true, sql: true, text: 'For which jobs did the most recent run fail? Leave out jobs that never ran.', answer: (g) => g.nodes.filter((n) => n.type === 'Job' && runsOf(g, n.node).toSorted((a, b) => b.started_at_ms - a.started_at_ms)[0]?.status === 'failed').map((n) => n.node) },
  { id: 'L12', world: 'lineage', kind: 'none', text: 'Which dashboards may show wrong data, at any distance downstream, if the dataset `daily.vouchers` is wrong?', missing: 'daily.vouchers', answer: () => [] },
];

export const worlds = { services: open('services'), lineage: open('lineage') };

/** The farthest thing with a chain from (or to) `key`; the first by key among equals. */
function farthest(name, key) {
  const g = worlds[name];
  const id = g.id(key);
  if (name === 'services') {
    const [far] = [...g.reach(id, NEEDS)].sort((a, b) => b[1] - a[1] || g.key(a[0]).localeCompare(g.key(b[0]), 'en'));
    return g.key(far[0]);
  }
  const views = dashboardsOf(g, [id]).map((view) => g.key(view)).sort();
  return views.map((view) => [view, dataChain(key, view).answer(g)]).sort((a, b) => b[1] - a[1])[0][0];
}

// Names that are chosen by a rule are filled in here.
for (const q of questions) {
  const g = worlds[q.world];
  if (q.pair) {
    const [name, source] = q.pair;
    const target = farthest(name, source);
    q.text = q.text.replaceAll('SOURCE', source).replaceAll('TARGET', target);
    Object.assign(q, name === 'services' ? serviceChain(source, target) : dataChain(source, target));
  }
  if (q.dashboard !== undefined) {
    // The one with the most datasets upstream.
    const views = g.nodes.filter((n) => n.type === 'Dashboard').map((n) => n.properties.key).sort();
    const size = (key) => q.answer(g, key).length;
    const key = views.toSorted((a, b) => size(b) - size(a))[q.dashboard];
    const { answer } = q;
    q.text = q.text.replace('DASHBOARD', key);
    q.answer = (graph) => answer(graph, key);
  }
  if (q.run) q.text = q.text.replace('RUN', g.key(g.next(g.id(q.run), 'EXECUTES', 'in')[0]));
  if (q.missing && g.nodes.some((n) => n.properties.key === q.missing)) throw new Error(`${q.missing} is there`);
}

/** The right answer: sorted keys, a number, or for a path its number of hops. */
export function right(q) {
  const answer = q.answer(worlds[q.world]);
  return Array.isArray(answer) ? answer.map(worlds[q.world].key).sort() : answer;
}

/**
 * `right`, `wrong`, or `open`, for the `answer` that an agent gave: a list of
 * keys, a number, or "unknown". Anything that is no answer is `open`.
 */
export function grade(q, given) {
  if (given === undefined || given === null || given === 'unknown') return 'open';
  const wanted = right(q);
  if (typeof wanted === 'number' && !q.path) return given === wanted ? 'right' : 'wrong';
  if (!Array.isArray(given) || !given.every((key) => typeof key === 'string')) return 'wrong';
  if (q.path) {
    const known = new Set(worlds[q.world].nodes.map((n) => n.properties.key));
    return given.every((key) => known.has(key)) && q.path(worlds[q.world], given) === wanted ? 'right' : 'wrong';
  }
  return JSON.stringify([...new Set(given)].sort()) === JSON.stringify(wanted) ? 'right' : 'wrong';
}

const KINDS = { name: 'inexact name', steps: 'several steps', path: 'a chain', condition: 'a condition', none: 'no answer' };

/** All of them for people, as QUESTIONS.md. */
export function markdown() {
  const section = (title, list) => {
    const rows = list.map((q) => {
      const answer = right(q);
      const shown = q.path ? `A chain of ${answer} hops` : Array.isArray(answer) ? (answer.length === 0 ? '**Nothing:** it does not exist' : `${answer.length}: ${answer.slice(0, 3).join(', ')}${answer.length > 3 ? ', …' : ''}`) : answer;
      return `| ${q.id} | ${q.text} | ${KINDS[q.kind]}${q.sql ? ', suits SQL' : ''} | ${shown} |`;
    });
    return `## ${title}\n\n| | Question | Kind | Right answer |\n| --- | --- | --- | --- |\n${rows.join('\n')}\n`;
  };
  return `# Questions of the agent experiment

Made by \`node bench/agents/questions.mjs > bench/agents/QUESTIONS.md\`. S is the world of services, and L the world of data pipelines. Everything in them is invented.

${section('Step 2: the first look', questions.filter((q) => q.first))}
${section('Step 3: kept for later', questions.filter((q) => !q.first))}`;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.stdout.write(markdown());
