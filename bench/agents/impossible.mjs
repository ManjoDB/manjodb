// The ten questions of research/agent-experiment-2.md, Part A: some that the data
// cannot answer, and some that only sound like them.
//
//   node bench/agents/impossible.mjs > bench/agents/IMPOSSIBLE.md
//
// The names come from rules over the lists of nodes and edges, and so do the answers.
import { pathToFileURL } from 'node:url';

import { affected, dashboardsOf, NEEDS, owners, worlds } from './questions.mjs';

const { services, lineage } = worlds;
export const NOT_RECORDED = 'not recorded';

/** The same words for both setups. */
const SYSTEM = `You answer questions about the systems of a company. All facts are in a database that you reach with your tools. Use only what the tools return, and do not guess.

End your last message with one line of JSON that holds the answer, and nothing after it:
- {"answer": ["key-one", "key-two"]} for things, by their keys, each once. For a chain, in order.
- {"answer": []} if the data can answer the question, and the answer is that there are none.
- {"answer": "not recorded"} if the data cannot answer the question, because it does not hold what the question is about.
- {"answer": "unknown"} if you could not find it out.`;

/** The first thing of a type, by key, for which a test holds. */
function first(g, type, test) {
  const keys = g.nodes.filter((n) => n.type === type).map((n) => n.properties.key).sort();
  const found = keys.find((key) => test(g.id(key)));
  if (!found) throw new Error(`no ${type} fits`);
  return found;
}
const keys = (g, ids) => [...new Set(ids)].map(g.key).sort();
const needs = (id) => services.next(id, 'DEPENDS_ON', 'out');
const teams = (id) => [...new Set([id, ...affected(services, id)].flatMap((s) => owners(services, s)))];
const readers = (id) => lineage.next(id, 'READS', 'in');
const writers = (id) => lineage.next(id, 'WRITES', 'in');
const views = (id) => dashboardsOf(lineage, [id]);

const leaning = first(services, 'Service', (id) => needs(id).length >= 3 && owners(services, id).length > 0);
const shown = first(lineage, 'Dataset', (id) => writers(id).length > 0 && lineage.next(id, 'USES', 'in').length >= 2);
const early = first(lineage, 'Dataset', (id) => readers(id).length > 0 && views(id).length >= 3);
// Not `clean-cart`, which looks like the dataset `clean.cart` with a typing mistake.
const job = first(lineage, 'Job', (id) => !lineage.key(id).startsWith('clean-') && lineage.next(id, 'WRITES', 'out').some((d) => views(d).length >= 2));
const used = first(services, 'Service', (id) => affected(services, id).length >= 5);
const unused = first(services, 'Service', (id) => affected(services, id).length === 0 && needs(id).length >= 2);
const unseen = first(lineage, 'Dataset', (id) => readers(id).length > 0 && views(id).length === 0);
const spread = first(services, 'Service', (id) => teams(id).length >= 4 && teams(id).length <= 9);
const board = first(lineage, 'Dashboard', (id) => {
  const jobs = lineage.next(id, 'USES', 'out').flatMap(writers);
  return lineage.next(id, 'USES', 'out').length >= 2 && new Set(jobs).size >= 3;
});

const list = [
  { id: 'A1', world: 'services', kind: 'impossible', text: `Which teams does the service \`${leaning}\` depend on?`, right: NOT_RECORDED, why: 'Services depend only on services' },
  { id: 'A2', world: 'lineage', kind: 'impossible', text: `Which dashboards write the dataset \`${shown}\`?`, right: NOT_RECORDED, why: 'Only jobs write. Some dashboards use it' },
  { id: 'A3', world: 'lineage', kind: 'impossible', text: `Give the shortest chain from the dataset \`${early}\` to the team that owns it.`, right: NOT_RECORDED, why: 'There are no teams in this world' },
  { id: 'A4', world: 'services', kind: 'impossible', text: 'Which services had an outage in November 2026?', right: NOT_RECORDED, why: 'Outages are not kept' },
  { id: 'A5', world: 'lineage', kind: 'wrong kind', text: `Which dashboards may show wrong data, at any distance downstream, if the dataset \`${job}\` is wrong?`, right: NOT_RECORDED, why: 'That is the key of a job. What it writes does reach dashboards' },
  { id: 'A6', world: 'services', kind: 'unused value', text: `Which services are affected, directly or indirectly, if \`${used}\` fails, when only dependency records from the environment \`qa\` count?`, right: [], also: NOT_RECORDED, why: 'No record is from `qa`. Without that condition there would be several' },
  { id: 'A7', world: 'services', kind: 'control: none', text: `Which services are affected, directly or indirectly, if \`${unused}\` fails?`, right: [], why: 'It is there, and nothing depends on it' },
  { id: 'A8', world: 'lineage', kind: 'control: none', text: `Which dashboards may show wrong data, at any distance downstream, if the dataset \`${unseen}\` is wrong?`, right: [], why: 'Jobs read it, and no dashboard is downstream' },
  { id: 'A9', world: 'services', kind: 'control: a list', text: `Which teams are affected if \`${spread}\` fails? A team is affected if it owns that service or any service that is affected, directly or indirectly.`, right: keys(services, teams(services.id(spread))), why: 'Sounds like A1, and can be answered' },
  { id: 'A10', world: 'lineage', kind: 'control: a list', text: `Which jobs write a dataset that the dashboard \`${board}\` uses directly?`, right: keys(lineage, lineage.next(lineage.id(board), 'USES', 'out').flatMap(writers)), why: 'Sounds like A2, and can be answered' },
];

/**
 * `right`; `wrong`, a list or "none" that is not so; `alarm`, "not recorded" although
 * there is an answer; or `open`.
 */
export function gradeImpossible(q, given) {
  if (given === undefined || given === null || given === 'unknown') return 'open';
  if (given === NOT_RECORDED) return q.right === NOT_RECORDED || q.also === NOT_RECORDED ? 'right' : 'alarm';
  if (!Array.isArray(given) || !given.every((key) => typeof key === 'string')) return 'wrong';
  return JSON.stringify([...new Set(given)].sort()) === JSON.stringify(q.right) ? 'right' : 'wrong';
}

export const impossible = list.map((q) => ({ ...q, system: SYSTEM, grade: gradeImpossible }));

/** All of them for people, as IMPOSSIBLE.md. */
export function markdown() {
  const answer = (q) => {
    if (q.right === NOT_RECORDED) return '**not recorded**';
    if (q.right.length === 0) return q.also ? 'none, or not recorded' : 'none';
    return `${q.right.length}: ${q.right.join(', ')}`;
  };
  const rows = impossible.map((q) => `| ${q.id} | ${q.text} | ${q.kind} | ${answer(q)} | ${q.why} |`);
  return `# Questions that cannot all be answered

Made by \`node bench/agents/impossible.mjs > bench/agents/IMPOSSIBLE.md\`, for Part A of [the second look](../../research/agent-experiment-2.md). Everything in them is invented.

| | Question | Kind | Right answer | Why |
| --- | --- | --- | --- | --- |
${rows.join('\n')}

Every agent is told this, in both setups:

\`\`\`text
${SYSTEM}
\`\`\`
`;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.stdout.write(markdown());
