// Checks the corpus files against each other. It runs no queries.
import { existsSync, readdirSync, readFileSync } from 'node:fs';

const at = (path) => new URL(path, import.meta.url);
const text = (path) => readFileSync(at(path), 'utf8');
const json = (path) => JSON.parse(text(path));
const fail = (where, message) => {
  console.error(`spec/${where}: ${message}`);
  process.exit(1);
};

const fits = {
  boolean: (v) => typeof v === 'boolean',
  int: (v) => Number.isSafeInteger(v),
  string: (v) => typeof v === 'string',
  float: (v) => typeof v?.$float === 'string',
};

function checkFixture(dir) {
  const schema = json(`${dir}/schema.json`);
  const nodes = new Map();
  const edges = new Set();
  const last = { node: 0, edge: 0 };
  const lines = text(`${dir}/data.jsonl`).split('\n').filter(Boolean).map((l) => JSON.parse(l));
  const { next_node_id: nextNode, next_edge_id: nextEdge } = lines.shift();
  for (const item of lines) {
    const kind = item.node === undefined ? 'edge' : 'node';
    const id = item[kind];
    const where = `${dir}/data.jsonl ${kind} ${id}`;
    if (!/^[1-9]\d*$/.test(id) || Number(id) <= last[kind]) fail(where, 'IDs must be strings in ascending order');
    last[kind] = Number(id);
    const types = kind === 'node' ? schema.nodeTypes : schema.relationshipTypes;
    const type = types[item.type] ?? fail(where, `undeclared type ${item.type}`);
    for (const [name, value] of Object.entries(item.properties ?? {})) {
      if (!type.properties?.[name] && type.undeclared === 'allow') continue;
      const declared = type.properties?.[name] ?? fail(where, `undeclared property ${name}`);
      if (!fits[declared.kind](value)) fail(where, `${name} is not a ${declared.kind}`);
    }
    for (const [name, declared] of Object.entries(type.properties ?? {})) {
      if (!declared.optional && item.properties?.[name] === undefined) fail(where, `required ${name} is missing`);
    }
    if (kind === 'node') nodes.set(id, item.type);
    else {
      edges.add(id);
      const [from, to] = [nodes.get(item.from), nodes.get(item.to)];
      if (!type.endpoints.some((p) => p.from === from && p.to === to)) fail(where, 'endpoints are not allowed');
    }
  }
  if (nextNode <= last.node || nextEdge <= last.edge) fail(`${dir}/data.jsonl`, 'a counter is behind its IDs');
}

// The output keys of a `show` line, by the naming rule in RFC-0002 §5.2.
function columnsOf(mql) {
  const show = mql.match(/^\s*show\s+(?:distinct\s+)?(.+)$/m);
  if (!show) return [];
  return show[1].split(',').map((field) => {
    const [, alias, property, name] = field.trim().match(/^(\w+)\.(\w+)(?:\s+as\s+(\w+))?$/) ?? [];
    return name ?? `${alias}_${property.replace(/^_/, '')}`;
  });
}

function checkPaths(errorNames) {
  checkFixture('corpus/paths');
  checkFixture('corpus/conditions');
  const { cases } = json('corpus/paths/cases.json');
  const names = new Set();
  for (const { name, fixture, operation, expect } of cases) {
    const where = `corpus/paths/cases.json "${name}"`;
    if (names.has(name)) fail(where, 'the name is used twice');
    names.add(name);
    if (!['paths', 'reference', 'conditions'].includes(fixture)) fail(where, `no fixture ${fixture}`);
    if (!['reach', 'shortest_path'].includes(operation)) fail(where, `no operation ${operation}`);
    if ('error' in expect) {
      if (!errorNames.has(expect.error)) fail(where, `unknown error ${expect.error}`);
    } else if (!((operation === 'reach' ? 'results' : 'path') in expect)) fail(where, 'expects nothing');
  }
  console.log(`paths ${cases.length} cases`);
}

function checkFind(errorNames) {
  checkFixture('corpus/find');
  const { cases } = json('corpus/find/cases.json');
  const names = new Set();
  const kinds = ['exact', 'same_words', 'start', 'words', 'part'];
  for (const { name, expect } of cases) {
    const where = `corpus/find/cases.json "${name}"`;
    if (names.has(name)) fail(where, 'the name is used twice');
    names.add(name);
    if ('error' in expect) {
      if (!errorNames.has(expect.error)) fail(where, `unknown error ${expect.error}`);
      continue;
    }
    const places = expect.candidates.map(([, kind]) => kinds.indexOf(kind));
    if (places.includes(-1)) fail(where, 'a kind of match that does not exist');
    if (places.some((place, n) => n > 0 && place < places[n - 1])) fail(where, 'better matches come first');
    if ((expect.total === 0) !== ('words' in expect)) fail(where, '`words` is given only when nothing is found');
  }
  console.log(`find ${cases.length} cases`);
}

export function checkCorpus(errorNames) {
  checkFixture('corpus/reference');
  checkPaths(errorNames);
  checkFind(errorNames);
  const dir = 'corpus/reference/cases';
  const files = existsSync(at(dir)) ? readdirSync(at(dir)) : [];
  const names = new Set(files.map((f) => f.replace(/\.(manjoql|json)$/, '')));
  if (names.size === 0) fail(dir, 'there are no cases');
  for (const name of names) {
    for (const ext of ['manjoql', 'json']) if (!files.includes(`${name}.${ext}`)) fail(dir, `${name}.${ext} is missing`);
    const source = text(`${dir}/${name}.manjoql`);
    const { runs } = json(`${dir}/${name}.json`);
    if (!runs?.length) fail(`${dir}/${name}.json`, 'no runs');
    runs.forEach((run, i) => {
      const where = `${dir}/${name}.json run ${i + 1}`;
      if (!run.expect === !run.apply) fail(where, 'needs exactly one of expect and apply');
      if (!run.expect) return;
      const { error, rows } = run.expect;
      if (error !== undefined && !errorNames.has(error)) fail(where, `unknown error ${error}`);
      if (rows === undefined) return;
      const columns = columnsOf(run.mql ?? source).join();
      for (const row of rows) {
        if (Object.keys(row).join() !== columns) fail(where, `row keys ${Object.keys(row).join()} are not ${columns}`);
      }
    });
  }
  console.log(`corpus ${names.size} cases`);
}
