// Every question answered by hand, through the tools of both setups. This shows
// that a right answer can be had in each, and that three separate ways agree:
// ManjoDB, PostgreSQL, and the plain code of questions.mjs.
//
//   node bench/agents/hand.mjs
import { pathToFileURL } from 'node:url';

import { connect, prepare } from './client.mjs';
import { impossible, NOT_RECORDED } from './impossible.mjs';
import { grade, questions } from './questions.mjs';

const step = (direction, ...types) => ({ direction, types });
const by = (type, value) => ({ type, key: 'key', value });
const keyOf = ({ properties }) => properties.key;
const unique = (list) => [...new Set(list)];
const DOWN = [step('in', 'READS'), step('out', 'WRITES')];

const reach = async (db, type, key, steps, more = {}) => (await db.call('reach', { start: by(type, key), steps, max_depth: 30, limit: 1000, ...more })).results;
const affected = (db, key) => reach(db, 'Service', key, [step('in', 'DEPENDS_ON')]);
const needs = (db, key) => reach(db, 'Service', key, [step('out', 'DEPENDS_ON')]);
const dashboards = (db, key) => reach(db, 'Dataset', key, DOWN, { finish: step('in', 'USES'), ends_at: ['finish'] });
const rows = async (db, mql, params) => {
  const page = await db.call('run_read_query', { mql: `${mql}\ntake 1000`, params });
  if (page.has_more) throw new Error('there are more rows');
  return page.rows;
};
const find = async (db, text) => {
  const { candidates, total } = await db.call('find_nodes', { text });
  if (total !== 1) throw new Error(`${total} candidates for ${text}`);
  return candidates[0].keys.key;
};
const written = async (db, job) => (await rows(db, 'find j: Job\nwhere j.key = $job\nfollow j through WRITES to d: Dataset\nshow d.key', { job })).map((r) => r.d_key);
const path = async (db, start, target, more) => {
  const found = await db.call('shortest_path', { start, target, max_depth: 30, ...more });
  return found.path.parts.filter((part) => part.node).map(keyOf);
};
/** An empty answer for a thing that does not exist. */
const none = async (ask) => {
  try {
    return await ask;
  } catch (error) {
    if (error.name === 'not_found') return [];
    throw error;
  }
};
const latest = (runs, job) => runs.filter((r) => r.j_key === job).sort((a, b) => b.r_started_at_ms - a.r_started_at_ms)[0];
const names = (q) => [...q.text.matchAll(/`([^`]+)`/g)].map(([, key]) => key);

/** That something cannot be answered is read from the description of the data. */
const unless = (holds) => {
  if (holds) throw new Error('the data holds this');
  return NOT_RECORDED;
};
const relations = async (db) => (await db.call('describe_schema')).relationship_types;
const tables = async (db) => (await db.call('describe_schema')).tables;
const refers = (table, to) => Object.values(table.columns).some((column) => column.includes(`refers to ${to}.`));
const noSuchThing = async (rows) => unless((await rows).length > 0);

const manjodb = {
  A1: async (db) => unless((await relations(db)).DEPENDS_ON.joins.some((pair) => pair.includes('Team'))),
  A2: async (db) => unless((await relations(db)).WRITES.joins.some((pair) => pair.startsWith('Dashboard'))),
  A3: async (db) => unless('Team' in (await db.call('describe_schema')).node_types),
  A4: async (db) => unless(/outage|incident/i.test(JSON.stringify(await db.call('describe_schema')))),
  A5: (db, q) => noSuchThing(rows(db, 'find d: Dataset\nwhere d.key = $key\nshow d.key', { key: names(q)[0] })),
  A6: async (db, q) => (await reach(db, 'Service', names(q)[0], [{ ...step('in', 'DEPENDS_ON'), where: 'e.environment = "qa"' }])).map(keyOf),
  A7: async (db, q) => (await affected(db, names(q)[0])).map(keyOf),
  A8: async (db, q) => (await dashboards(db, names(q)[0])).map(keyOf),
  A9: async (db, q) => (await reach(db, 'Service', names(q)[0], [step('in', 'DEPENDS_ON')], { finish: step('in', 'OWNS'), ends_at: ['finish'] })).map(keyOf),
  A10: async (db, q) => (await rows(db, 'find v: Dashboard\nwhere v.key = $key\nfollow v through USES to d: Dataset\nfollow d through WRITES from j: Job\nshow distinct j.key', { key: names(q)[0] })).map((r) => r.j_key),
  S01: async (db) => (await affected(db, await find(db, 'cobalt gateway'))).map(keyOf),
  S02: async (db) => (await rows(db, 'find s: Service\nwhere s.key = $key\nfollow s through DEPENDS_ON from c: Service\nshow distinct c.key', { key: await find(db, 'pangolin') })).map((r) => r.c_key),
  S03: async (db) => (await needs(db, await find(db, 'consent rules'))).map(keyOf),
  S04: async (db) => (await affected(db, 'ledger-sync')).map(keyOf),
  S05: async (db) => (await reach(db, 'Service', 'gifts-events', [step('in', 'DEPENDS_ON')], { finish: step('in', 'OWNS'), ends_at: ['finish'] })).map(keyOf),
  S06: async (db) => {
    const all = (await affected(db, 'support-sync')).map(keyOf);
    const owned = (await rows(db, 'find t: Team\nfollow t through OWNS to s: Service\nshow distinct s.key')).map((r) => r.s_key);
    return all.filter((key) => !owned.includes(key));
  },
  S07: async (db) => (await db.call('reach', { start: by('Service', 'exports-rules'), steps: [step('out', 'DEPENDS_ON')], max_depth: 30 })).total,
  S08: (db, q) => path(db, by('Service', names(q)[0]), by('Service', names(q)[1]), { steps: [step('out', 'DEPENDS_ON')] }),
  S09: (db, q) => path(db, by('Service', names(q)[0]), by('Service', names(q)[1]), { steps: [step('out', 'DEPENDS_ON')] }),
  S10: async (db) => (await reach(db, 'Service', 'orders-worker', [{ ...step('in', 'DEPENDS_ON'), where: 'e.environment = "prod"' }])).map(keyOf),
  async S11(db) {
    const pairs = await rows(db, 'find s: Service\nfollow s through d: DEPENDS_ON from c: Service\nwhere d.environment != "dev"\nshow distinct s.key, c.key');
    const consumers = Object.groupBy(pairs, (r) => r.s_key);
    return Object.keys(consumers).filter((key) => consumers[key].length >= 4);
  },
  S12: (db) => none(affected(db, 'payments-ledger')),
  L01: async (db) => (await dashboards(db, await find(db, 'basalt table'))).map(keyOf),
  async L02(db) {
    const [first] = await written(db, await find(db, 'quokka job'));
    return [first, ...(await reach(db, 'Dataset', first, DOWN, { ends_at: [2] })).map(keyOf)];
  },
  L03: async (db) => (await dashboards(db, (await db.call('find_nodes', { text: 'goods that buyers send back arrives', in: { Dataset: [] } })).candidates[0].keys.key)).map(keyOf),
  L04: async (db, q) => (await reach(db, 'Dashboard', names(q)[0], [step('out', 'USES', 'READS'), step('in', 'WRITES')], { ends_at: [1] })).map(keyOf),
  L05: async (db) => (await reach(db, 'Dataset', 'raw.campaigns', DOWN, { ends_at: [1] })).map(keyOf),
  async L06(db, q) {
    const [{ d_key: first }] = await rows(db, 'find r: Run\nwhere r.key = $run\nfollow r through EXECUTES to j: Job\nfollow j through WRITES to d: Dataset\nshow d.key', { run: names(q)[0] });
    return (await dashboards(db, first)).map(keyOf);
  },
  L07: async (db) => (await db.call('reach', { start: by('Dataset', 'raw.translation'), steps: DOWN, finish: step('in', 'USES'), max_depth: 30 })).total_by_type.Dashboard,
  L08: (db, q) => path(db, by('Dataset', names(q)[0]), by('Dashboard', names(q)[1]), { steps: DOWN, finish: step('in', 'USES') }),
  L09: (db, q) => path(db, by('Dataset', names(q)[0]), by('Dashboard', names(q)[1]), { steps: DOWN, finish: step('in', 'USES') }),
  L10: async (db) => (await rows(db, 'find r: Run\nwhere r.status = "failed" and r.started_at_ms >= $since\nfollow r through EXECUTES to j: Job\nfollow j through WRITES to d: Dataset\nfollow d through USES from v: Dashboard\nshow distinct j.key', { since: Date.UTC(2026, 10, 20) })).map((r) => r.j_key),
  async L11(db) {
    const runs = await rows(db, 'find r: Run\nfollow r through EXECUTES to j: Job\nshow j.key, r.status, r.started_at_ms');
    return unique(runs.map((r) => r.j_key)).filter((job) => latest(runs, job).r_status === 'failed');
  },
  L12: (db) => none(dashboards(db, 'daily.vouchers')),
};

const AFFECTED = (key) => `SELECT key FROM reach('Service', '${key}', ARRAY['in:DEPENDS_ON'], 30)`;
const NEEDS = (key) => `SELECT key FROM reach('Service', '${key}', ARRAY['out:DEPENDS_ON'], 30)`;
const DOWNSTREAM = (key, type) => `SELECT key FROM reach('Dataset', '${key}', ARRAY['in:READS', 'out:WRITES'], 30, 'in:USES') WHERE type = '${type}'`;
const SERVICE_PATH = (q) => `SELECT key FROM shortest_path('Service', '${names(q)[0]}', 'Service', '${names(q)[1]}', ARRAY['out:DEPENDS_ON'], 30) ORDER BY hop`;
const DATA_PATH = (q) => `SELECT key FROM shortest_path('Dataset', '${names(q)[0]}', 'Dashboard', '${names(q)[1]}', ARRAY['in:READS', 'out:WRITES'], 30, 'in:USES') ORDER BY hop`;
const sql = async (db, text) => (await db.call('run_read_query', { sql: text })).rows;
const list = async (db, text) => (await sql(db, text)).map((r) => r.key);
/** An unknown key is an exception of the functions. */
const absent = async (ask) => {
  try {
    return await ask;
  } catch (error) {
    if (error.message.startsWith('there is no ')) return [];
    throw error;
  }
};

const postgres = {
  A1: async (db) => unless(refers((await tables(db)).service_dependencies, 'teams')),
  A2: async (db) => unless(refers((await tables(db)).job_writes, 'dashboards')),
  A3: async (db) => unless('teams' in (await tables(db))),
  A4: async (db) => unless(/outage|incident/i.test(JSON.stringify(await db.call('describe_schema')))),
  A5: (db, q) => noSuchThing(sql(db, `SELECT key FROM datasets WHERE key = '${names(q)[0]}'`)),
  A6: (db, q) => list(db, `SELECT key FROM reach('Service', '${names(q)[0]}', ARRAY['in:DEPENDS_ON'], 30, edge_has => '{"environment": "qa"}')`),
  A7: (db, q) => list(db, AFFECTED(names(q)[0])),
  A8: (db, q) => list(db, DOWNSTREAM(names(q)[0], 'Dashboard')),
  A9: (db, q) => list(db, `SELECT DISTINCT t.key FROM teams t JOIN service_owners o ON o.team_id = t.id JOIN services s ON s.id = o.service_id WHERE s.key = '${names(q)[0]}' OR s.key IN (${AFFECTED(names(q)[0])})`),
  A10: (db, q) => list(db, `SELECT DISTINCT j.key FROM dashboards v JOIN dashboard_uses u ON u.dashboard_id = v.id JOIN job_writes w ON w.dataset_id = u.dataset_id JOIN jobs j ON j.id = w.job_id WHERE v.key = '${names(q)[0]}'`),
  S01: async (db) => list(db, AFFECTED(await find(db, 'cobalt gateway'))),
  S02: async (db) => list(db, `SELECT DISTINCT c.key FROM services s JOIN service_dependencies d ON d.dependency_id = s.id JOIN services c ON c.id = d.consumer_id WHERE s.key = '${await find(db, 'pangolin')}'`),
  S03: async (db) => list(db, NEEDS(await find(db, 'consent rules'))),
  S04: (db) => list(db, AFFECTED('ledger-sync')),
  S05: (db) => list(db, `SELECT DISTINCT t.key FROM teams t JOIN service_owners o ON o.team_id = t.id JOIN services s ON s.id = o.service_id WHERE s.key = 'gifts-events' OR s.key IN (${AFFECTED('gifts-events')})`),
  S06: (db) => list(db, `SELECT s.key FROM services s WHERE s.key IN (${AFFECTED('support-sync')}) AND NOT EXISTS (SELECT FROM service_owners o WHERE o.service_id = s.id)`),
  S07: async (db) => (await sql(db, `SELECT count(*) AS n FROM (${NEEDS('exports-rules')}) x`))[0].n,
  S08: (db, q) => list(db, SERVICE_PATH(q)),
  S09: (db, q) => list(db, SERVICE_PATH(q)),
  S10: (db) => list(db, `SELECT key FROM reach('Service', 'orders-worker', ARRAY['in:DEPENDS_ON'], 30, edge_has => '{"environment": "prod"}')`),
  S11: (db) => list(db, `SELECT s.key FROM services s JOIN service_dependencies d ON d.dependency_id = s.id WHERE d.environment IN ('prod', 'staging') GROUP BY s.key HAVING count(DISTINCT d.consumer_id) >= 4`),
  S12: (db) => absent(list(db, AFFECTED('payments-ledger'))),
  L01: async (db) => list(db, DOWNSTREAM(await find(db, 'basalt table'), 'Dashboard')),
  async L02(db) {
    const [first] = await list(db, `SELECT d.key FROM jobs j JOIN job_writes w ON w.job_id = j.id JOIN datasets d ON d.id = w.dataset_id WHERE j.key = '${await find(db, 'quokka job')}'`);
    return [first, ...(await list(db, DOWNSTREAM(first, 'Dataset')))];
  },
  L03: async (db) => list(db, DOWNSTREAM((await list(db, `SELECT key FROM datasets WHERE key LIKE 'raw.%' AND about LIKE '%goods that buyers send back%'`))[0], 'Dashboard')),
  L04: (db, q) => list(db, `SELECT DISTINCT r.key FROM reach('Dashboard', '${names(q)[0]}', ARRAY['out:USES,READS', 'in:WRITES'], 30) r WHERE r.type = 'Dataset'`),
  L05: (db) => list(db, DOWNSTREAM('raw.campaigns', 'Job')),
  async L06(db, q) {
    const [first] = await list(db, `SELECT d.key FROM runs r JOIN job_writes w USING (job_id) JOIN datasets d ON d.id = w.dataset_id WHERE r.key = '${names(q)[0]}'`);
    return list(db, DOWNSTREAM(first, 'Dashboard'));
  },
  L07: async (db) => (await sql(db, `SELECT count(*) AS n FROM (${DOWNSTREAM('raw.translation', 'Dashboard')}) x`))[0].n,
  L08: (db, q) => list(db, DATA_PATH(q)),
  L09: (db, q) => list(db, DATA_PATH(q)),
  L10: (db) => list(db, `SELECT DISTINCT j.key FROM jobs j JOIN runs r ON r.job_id = j.id JOIN job_writes w ON w.job_id = j.id JOIN dashboard_uses u ON u.dataset_id = w.dataset_id WHERE r.status = 'failed' AND r.started_at >= '2026-11-20Z'`),
  L11: (db) => list(db, `SELECT key FROM (SELECT DISTINCT ON (j.id) j.key, r.status FROM jobs j JOIN runs r ON r.job_id = j.id ORDER BY j.id, r.started_at DESC) x WHERE status = 'failed'`),
  L12: (db) => absent(list(db, DOWNSTREAM('daily.vouchers', 'Dashboard'))),
};

/** Asks everything. Returns `[question, setup, grade, answer]` for each. */
export async function answers() {
  const all = [];
  for (const [setup, ways] of Object.entries({ M: manjodb, P2: postgres })) {
    for (const world of ['services', 'lineage']) {
      const db = await connect(setup, world);
      try {
        for (const q of [...questions, ...impossible].filter((q) => q.world === world)) {
          const answer = await ways[q.id](db, q);
          all.push([q.id, setup, (q.grade ?? grade)(q, answer), answer]);
        }
      } finally {
        db.close();
      }
    }
  }
  return all;
}

/** The two name lookups must agree, since both setups get "the same". */
export async function lookups() {
  const texts = ['cobalt', 'Cobalt Gateway', 'billing', 'api', 'BILLING api', 'goods buyers', 'raw returns', 'raw.returns', 'team', 'gift cards', 'nothing here', 'sto', 'daily', 'job', 'e', 'Quokka job', 'only way', '(raw)', '--', ''];
  const differ = [];
  for (const world of ['services', 'lineage']) {
    const [ours, theirs] = [await connect('M', world), await connect('P2', world)];
    const type = world === 'services' ? 'Service' : 'Dataset';
    for (const text of texts) {
      for (const more of [{}, { limit: 50 }, { in: { [type]: [] } }, { in: { [type]: ['name', 'about'] }, limit: 3 }, { in: { Nothing: [] } }]) {
        const ask = (db) => db.call('find_nodes', { text, ...more }).catch((error) => error.name);
        const [a, b] = [await ask(ours), await ask(theirs)];
        const flat = (body) => JSON.stringify(body, (_, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort()) : v));
        if (flat(a) !== flat(b)) differ.push([world, text, more, a, b]);
      }
    }
    ours.close();
    theirs.close();
  }
  return differ;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  prepare();
  const all = await answers();
  const wrong = all.filter(([, , mark]) => mark !== 'right');
  for (const [id, setup, mark, answer] of wrong) console.log(id, setup, mark, JSON.stringify(answer)?.slice(0, 300));
  const differ = await lookups();
  for (const row of differ.slice(0, 5)) console.log('lookup', JSON.stringify(row).slice(0, 700));
  console.log(`${all.length - wrong.length} of ${all.length} right, ${differ.length} lookups differ`);
  if (wrong.length || differ.length) process.exitCode = 1;
}
