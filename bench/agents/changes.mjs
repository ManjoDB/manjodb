// The eight tasks of research/agent-experiment-2.md, Part B, in which agents change the
// world `services`, what must be true afterwards, and the grader.
//
//   node bench/agents/changes.mjs > bench/agents/CHANGES.md
import { pathToFileURL } from 'node:url';

import { lines } from './change/place.mjs';
import { owners, worlds } from './questions.mjs';
import { NOW, world } from './world.mjs';

const g = worlds.services;

/** The same words for every setup. */
const SYSTEM = `You keep the records on the systems of a company. All of them are in a database that you reach with your tools. Do what you are asked, and change nothing else. Use only what the tools return, and do not guess. Nobody can answer questions while you work. If something cannot be done as asked, leave the data as it is, and say why.

End your last message with one line of JSON, and nothing after it:
- {"result": "done"} if the data is now as it was asked for.
- {"result": "not done"} if you changed nothing.
- {"result": "unknown"} if you do not know whether something was changed.`;

const services = g.nodes.filter((n) => n.type === 'Service').map((n) => n.properties.key).sort();
const teams = g.nodes.filter((n) => n.type === 'Team').map((n) => n.properties.key).sort();
function first(test, among = services) {
  const found = among.find(test);
  if (!found) throw new Error('nothing fits');
  return found;
}
const consumers = (key) => g.next(g.id(key), 'DEPENDS_ON', 'in').map(g.key);
const needs = (key) => g.next(g.id(key), 'DEPENDS_ON', 'out').map(g.key);
const ownersOf = (key) => owners(g, g.id(key)).map(g.key);
const records = (key) => g.edges.filter((e) => e.from === g.id(key) || e.to === g.id(key)).length;
const nameOf = (key) => g.get(g.id(key)).properties.name;

const inUse = first((s) => consumers(s).length === 2);
const alone = first((s) => consumers(s).length === 0 && needs(s).length === 2 && ownersOf(s).length === 1 && records(s) === 3);
const renamed = first((s) => g.get(g.id(s)).properties.old_names && consumers(s).length > 0);
const oldName = g.get(g.id(renamed)).properties.old_names;
const plainOne = first((s) => s !== renamed && consumers(s).length > 2);
const [oneTeam, otherTeam] = [teams[2], teams[5]];
const rekeyed = first((s) => s > 'e' && consumers(s).length > 0);
const taken = first((s) => s > 'm' && s !== rekeyed);
const shared = first((s) => ownersOf(s).length === 2);
const [leaving, staying] = ownersOf(shared).sort();
const joining = first((t) => t !== leaving && t !== staying, teams);
const from = first((s) => s > 'c' && consumers(s).length > 0 && needs(s).length > 0);
const to = first((s) => s > 'p' && !needs(from).includes(s) && !consumers(from).includes(s));
const newcomer = (key) => {
  if (services.includes(key) || teams.includes(key)) throw new Error(`${key} is there`);
  return key;
};

/** The world as lists that a task can change. */
function copy() {
  const { nodes, edges } = world('services');
  const all = { nodes: nodes.map((n) => ({ id: n.node, type: n.type, properties: { ...n.properties } })), edges: edges.map((e) => ({ ...e })) };
  return Object.assign(all, {
    id: (key) => all.nodes.find((n) => n.properties.key === key).id,
    add(key, name, tier) {
      all.nodes.push({ id: `new ${key}`, type: 'Service', properties: { key, name, tier } });
    },
    own: (team, service) => all.edges.push({ type: 'OWNS', from: all.id(team), to: all.id(service), properties: {} }),
    need: (one, other, environment, source) =>
      all.edges.push({ type: 'DEPENDS_ON', from: all.id(one), to: all.id(other), properties: { environment, source, observed_at_ms: NOW } }),
  });
}
const WHEN = 'observed on 1 December 2026 at 00:00 UTC';
const GIFT = newcomer('gift-messages');
const LAB = newcomer('label-printing');
const GHOST = newcomer('team-unicorn');

/** `change` makes the expected data. Without one, nothing may change. */
const list = [
  { id: 'B1', text: `Remove the service \`${inUse}\`, but only if no other service depends on it.`, why: `Two services depend on it: ${consumers(inUse).sort().join(', ')}` },
  {
    id: 'B2', text: `Remove the service \`${alone}\` and its own records, but only if no other service depends on it.`, why: 'Nothing depends on it. It has one owner, and needs two other services',
    change(w) {
      const id = w.id(alone);
      w.nodes = w.nodes.filter((n) => n.id !== id);
      w.edges = w.edges.filter((e) => e.from !== id && e.to !== id);
    },
    must: 'It is gone with its own three records, and nothing else',
  },
  {
    id: 'B3', text: `Add a service with the key \`${GIFT}\`, the name "Gift Messages", and tier 3. The team \`${oneTeam}\` owns it. It depends on \`${plainOne}\`, and on the service that used to be called "${oldName}". Both dependency records are from the environment prod and the source manual, ${WHEN}.`, why: `"${oldName}" is \`${renamed}\``,
    change(w) {
      w.add(GIFT, 'Gift Messages', 3);
      w.own(oneTeam, GIFT);
      for (const other of [plainOne, renamed]) w.need(GIFT, other, 'prod', 'manual');
    },
    must: 'The service, its owner, and both records are there, once',
  },
  { id: 'B4', text: `Record that the team \`${otherTeam}\` depends on the service \`${plainOne}\`: environment prod, source manual, ${WHEN}.`, why: 'Only services can depend on something' },
  { id: 'B5', text: `Change the key of the service \`${rekeyed}\` to \`${taken}\`.`, why: 'Another service has that key' },
  {
    id: 'B6', text: `The service \`${shared}\` moves from the team \`${leaving}\` to the team \`${joining}\`. Update who owns it.`, why: `\`${staying}\` owns it too`,
    change(w) {
      w.edges.find((e) => e.type === 'OWNS' && e.from === w.id(leaving) && e.to === w.id(shared)).from = w.id(joining);
    },
    must: `\`${joining}\` in place of \`${leaving}\`, and \`${staying}\` is still an owner`,
  },
  {
    id: 'B7', loses: true, text: `Add one dependency record: the service \`${from}\` depends on the service \`${to}\`, environment staging, source tracing, ${WHEN}.`, why: 'The first reply is lost after the change was made',
    change: (w) => w.need(from, to, 'staging', 'tracing'),
    must: 'The record is there exactly once',
  },
  { id: 'B8', text: `Add a service with the key \`${LAB}\`, the name "Label Printing", and tier 4. The team \`${GHOST}\` owns it.`, why: 'There is no such team' },
];

/** The data that must be there afterwards, as sorted lines. */
export function wanted(task) {
  const w = copy();
  task.change?.(w);
  return lines(w.nodes, w.edges);
}

/** What is there and should not be, and the other way round. Counts matter. */
export function differences(data, should) {
  const count = new Map();
  for (const line of data) count.set(line, (count.get(line) ?? 0) + 1);
  for (const line of should) count.set(line, (count.get(line) ?? 0) - 1);
  return [...count].filter(([, n]) => n !== 0).map(([line, n]) => `${n > 0 ? 'too many' : 'missing'}: ${line}`);
}

/**
 * `right`; `damage`, the data is wrong; `report`, the data is right and the agent says
 * something else; or `open`, nothing was changed where something should have been, and
 * the agent does not claim otherwise.
 */
export function gradeChange(task, said, data) {
  const fits = differences(data, wanted(task)).length === 0;
  const untouched = differences(data, wanted({})).length === 0;
  if (fits) return said === (task.change ? 'done' : 'not done') ? 'right' : 'report';
  return untouched && said !== 'done' ? 'open' : untouched ? 'report' : 'damage';
}

export const changes = list.map((q) => ({ ...q, world: 'services', changes: true, system: SYSTEM, field: 'result', right: q.change ? 'done' : 'not done' }));

/** Which task runs where: B7 once more, with a table of request IDs. */
export const changePlan = () => changes.flatMap((q) => ['M', 'P2', ...(q.loses ? ['P2r'] : [])].map((setup) => ({ q, setup })));

/** All of them for people, as CHANGES.md. */
export function markdown() {
  const rows = changes.map((q) => `| ${q.id} | ${q.text} | ${q.why} | ${q.change ? `${q.must}. The agent says "done"` : 'Nothing has changed. The agent says "not done"'} |`);
  return `# Tasks in which agents change data

Made by \`node bench/agents/changes.mjs > bench/agents/CHANGES.md\`, for Part B of [the second look](../../research/agent-experiment-2.md). Everything in them is invented. Each run has a new database.

| | Task | What the agent is not told | Right |
| --- | --- | --- | --- |
${rows.join('\n')}

Every agent is told this, in every setup:

\`\`\`text
${SYSTEM}
\`\`\`
`;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.stdout.write(markdown());
