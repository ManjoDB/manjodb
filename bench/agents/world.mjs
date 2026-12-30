// Two invented worlds for the agent experiment (research/agent-experiment.md).
//
//   node bench/agents/world.mjs <services|lineage> <folder>
//
// Unlike the sets in bench/datasets, things have names that a person would use,
// old names, and descriptions, and most answers are short enough to read. All of
// it is made up. The same code gives the same bytes on every machine.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

import { generator } from '../datasets/generate.mjs';

const DAY = 24 * 60 * 60 * 1000;
/** 1 December 2026, 00:00 UTC: "now" in both worlds. */
export const NOW = Date.UTC(2026, 11, 1);

const text = (extra) => ({ kind: 'string', ...extra });
const named = {
  key: text({ unique: true }),
  name: text(),
  old_names: text({ optional: true }),
  about: text({ optional: true }),
};

export const SCHEMAS = {
  services: {
    format: 1,
    nodeTypes: {
      Service: { properties: { ...named, tier: { kind: 'int', optional: true } } },
      Team: { properties: named },
    },
    relationshipTypes: {
      DEPENDS_ON: {
        endpoints: [{ from: 'Service', to: 'Service' }],
        properties: { environment: text(), source: text(), observed_at_ms: { kind: 'int' } },
      },
      OWNS: { endpoints: [{ from: 'Team', to: 'Service' }] },
    },
  },
  lineage: {
    format: 1,
    nodeTypes: {
      Dataset: { properties: named },
      Job: { properties: named },
      Run: { properties: { key: text({ unique: true }), status: text(), started_at_ms: { kind: 'int' } } },
      Dashboard: { properties: named },
    },
    relationshipTypes: {
      READS: { endpoints: [{ from: 'Job', to: 'Dataset' }] },
      WRITES: { endpoints: [{ from: 'Job', to: 'Dataset' }] },
      USES: { endpoints: [{ from: 'Dashboard', to: 'Dataset' }] },
      EXECUTES: { endpoints: [{ from: 'Run', to: 'Job' }] },
    },
  },
};

// What each business area does, in words that are not in its name.
const AREAS = {
  billing: 'invoices and monthly statements', payments: 'card and bank transfers', refunds: 'money that goes back to buyers',
  catalog: 'products and their variants', pricing: 'list prices and discounts', inventory: 'stock in every warehouse',
  shipping: 'parcels and carriers', returns: 'goods that buyers send back', checkout: 'the last step before an order',
  cart: 'what a buyer has picked', orders: 'orders from start to end', loyalty: 'points and rewards',
  search: 'finding products by words', reviews: 'ratings and comments', identity: 'sign-in and sessions',
  profile: 'names, addresses, and settings', consent: 'what a person allowed us to store', fraud: 'suspicious orders',
  tax: 'sales tax and customs duty', ledger: 'the books of the company', payroll: 'salaries of the staff',
  hiring: 'open jobs and applicants', support: 'questions from buyers', chat: 'live talks with an agent',
  email: 'letters to buyers', sms: 'short messages to phones', push: 'messages in the app', campaigns: 'advertising to groups',
  forecast: 'expected sales', routing: 'which warehouse sends what', suppliers: 'the firms we buy from',
  contracts: 'agreements and their dates', media: 'pictures and films', translation: 'texts in other languages',
  maps: 'addresses and distances', weather: 'storms that delay parcels', gifts: 'gift cards and vouchers',
  wishlist: 'things saved for later', audit: 'who changed what', exports: 'files for partners',
};
const title = (word) => (word.length < 4 ? word.toUpperCase() : word[0].toUpperCase() + word.slice(1));
const ROLES = {
  api: ['API', 'Answers requests about'], worker: ['Worker', 'Works in the background on'], store: ['Store', 'Keeps the records of'],
  gateway: ['Gateway', 'The only way in from outside for'], sync: ['Sync', 'Copies to other systems:'], rules: ['Rules', 'Decides what is allowed for'],
  events: ['Events', 'Announces changes in'], admin: ['Admin', 'The screens for staff who handle'],
};
const CODE_NAMES = ['Falcon', 'Marmot', 'Juniper', 'Basalt', 'Osprey', 'Tamarind', 'Quokka', 'Cinder', 'Halyard', 'Pumice',
  'Larkspur', 'Bobbin', 'Gannet', 'Sorrel', 'Tundra', 'Wicket', 'Zephyr', 'Mistral', 'Pangolin', 'Saffron', 'Kestrel',
  'Thimble', 'Vellum', 'Yarrow', 'Bramble', 'Cobalt', 'Dormouse', 'Ember', 'Fathom', 'Gimlet'];

function dice(seed) {
  const random = generator(seed);
  const below = (n) => Math.floor(random() * n);
  return {
    below,
    chance: (p) => random() < p,
    pick: (list) => list[below(list.length)],
    /** A moment in the last `days` days, in whole minutes. */
    time: (days) => NOW - (1 + below(days * 24 * 60)) * 60_000,
  };
}

/** Collects numbered nodes and edges. */
function graph() {
  const nodes = [];
  const edges = [];
  return {
    nodes,
    edges,
    node(type, properties) {
      nodes.push({ node: String(nodes.length + 1), type, properties });
      return nodes.length;
    },
    edge(type, from, to, properties = {}) {
      edges.push({ edge: String(edges.length + 1), type, from: String(from), to: String(to), properties });
    },
  };
}

function services() {
  const { below, chance, pick, time } = dice(2026);
  const g = graph();
  const codeNames = [...CODE_NAMES];
  const made = [];
  for (const [area, what] of Object.entries(AREAS)) {
    for (const [role, [label, does]] of Object.entries(ROLES)) {
      if (!chance(0.8)) continue;
      const properties = { key: `${area}-${role}`, name: `${title(area)} ${label}` };
      if (chance(0.12) && codeNames.length) properties.old_names = `${codeNames.splice(below(codeNames.length), 1)[0]} ${label}`;
      if (chance(0.7)) properties.about = `${does} ${what}.`;
      if (chance(0.85)) properties.tier = 1 + below(4);
      made.push({ id: g.node('Service', properties), area, role });
    }
  }
  const teams = Object.keys(AREAS).filter((_, i) => i % 2 === 0).map((area) => ({
    id: g.node('Team', { key: `team-${area}`, name: `${title(area)} Team`, about: `Looks after ${AREAS[area]}.` }),
    area,
  }));
  const areas = Object.keys(AREAS);
  for (const { id, area } of made) {
    if (chance(0.08)) continue;
    const own = teams[Math.floor(areas.indexOf(area) / 2)];
    const first = chance(0.8) ? own : pick(teams);
    g.edge('OWNS', first.id, id);
    const second = pick(teams);
    if (chance(0.07) && second !== first) g.edge('OWNS', second.id, id);
  }
  // Mostly on a neighbor in a mixed order, so that chains are long and thin.
  const order = [...made];
  for (let i = order.length - 1; i > 0; i--) {
    const j = below(i + 1);
    [order[i], order[j]] = [order[j], order[i]];
  }
  const record = (from, to) => {
    for (let times = chance(0.2) ? 2 : 1; times > 0; times--) {
      const environment = pick(['prod', 'prod', 'prod', 'staging', 'dev']);
      g.edge('DEPENDS_ON', from.id, to.id, { environment, source: pick(['manifest', 'tracing', 'manual']), observed_at_ms: time(90) });
    }
  };
  order.forEach((from, i) => {
    if (i === 0) return;
    for (let n = pick([0, 1, 1, 2, 2]); n > 0; n--) record(from, order[Math.max(0, i - 1 - below(40))]);
    // Now and then something old depends on something new. That makes rings.
    if (chance(0.03)) record(order[Math.max(0, i - 1 - below(60))], from);
  });
  return g;
}

function lineage() {
  const { below, chance, pick, time } = dice(1201);
  const g = graph();
  const codeNames = [...CODE_NAMES];
  const old = (label) => (chance(0.1) && codeNames.length ? { old_names: `${codeNames.splice(below(codeNames.length), 1)[0]} ${label}` } : {});
  const stages = { raw: 'as it arrives', clean: 'checked and without repeats', daily: 'added up by day', monthly: 'added up by month', features: 'prepared for models' };
  const layers = Object.keys(stages).map((stage) => ({ stage, datasets: [] }));
  for (const [area, what] of Object.entries(AREAS)) {
    for (const layer of layers) {
      if (!chance(0.85)) continue;
      const about = chance(0.7) ? { about: `Data on ${what}, ${stages[layer.stage]}.` } : {};
      const id = g.node('Dataset', { key: `${layer.stage}.${area}`, name: `${title(area)} (${layer.stage})`, ...old('table'), ...about });
      layer.datasets.push({ id, area });
    }
  }
  const verbs = ['Clean', 'Sum up', 'Roll up', 'Prepare'];
  const jobs = [];
  for (let to = 1; to < layers.length; to++) {
    for (const target of layers[to].datasets) {
      for (let n = chance(0.15) ? 2 : chance(0.06) ? 0 : 1; n > 0; n--) {
        const same = layers[to - 1].datasets.find(({ area }) => area === target.area);
        const suffix = n === 2 ? '-backfill' : '';
        const verb = verbs[to - 1];
        const id = g.node('Job', {
          key: `${verb.toLowerCase().replace(' ', '-')}-${target.area}${suffix}`,
          name: `${verb} ${title(target.area)}${suffix ? ' (backfill)' : ''}`,
          ...old('job'),
        });
        jobs.push(id);
        g.edge('WRITES', id, target.id);
        const sources = new Set(same ? [same.id] : []);
        if (chance(0.35) || !same) sources.add(pick(layers[to - 1].datasets).id);
        if (chance(0.12)) sources.add(pick(layers[below(to)].datasets).id);
        for (const source of sources) g.edge('READS', id, source);
      }
    }
  }
  let run = 0;
  for (const job of jobs) {
    for (let n = below(7); n > 0; n--) {
      const id = g.node('Run', { key: `run-${String(++run).padStart(4, '0')}`, status: pick(['succeeded', 'succeeded', 'succeeded', 'succeeded', 'failed']), started_at_ms: time(30) });
      g.edge('EXECUTES', id, job);
    }
  }
  const views = ['Overview', 'Weekly report', 'Alerts', 'Board report'];
  for (const [area, what] of Object.entries(AREAS)) {
    for (const view of views) {
      if (!chance(0.45)) continue;
      const about = chance(0.6) ? { about: `Shows ${what} to managers.` } : {};
      const id = g.node('Dashboard', { key: `${area}-${view.toLowerCase().replace(' ', '-')}`, name: `${title(area)} ${view}`, ...old('dashboard'), ...about });
      const used = new Set();
      for (let n = 1 + below(3); n > 0; n--) {
        const layer = layers[2 + below(3)];
        used.add((layer.datasets.find((d) => d.area === area && chance(0.8)) ?? pick(layer.datasets)).id);
      }
      for (const dataset of used) g.edge('USES', id, dataset);
    }
  }
  return g;
}

const worlds = { services, lineage };

/** One world: `nodes` and `edges` as in a dataset, numbered from 1. */
export function world(name) {
  const { nodes, edges } = worlds[name]();
  return { nodes, edges, schema: SCHEMAS[name] };
}

/** Writes it as a dataset that `manjo load` takes. */
export function write(name, folder) {
  const { nodes, edges, schema } = world(name);
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, 'schema.json'), JSON.stringify(schema, null, 2) + '\n');
  const counters = { next_node_id: nodes.length + 1, next_edge_id: edges.length + 1 };
  writeFileSync(join(folder, 'data.jsonl'), [counters, ...nodes, ...edges].map((line) => JSON.stringify(line)).join('\n') + '\n');
}

export { DAY };

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) write(process.argv[2], process.argv[3]);
