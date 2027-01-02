// Every task of Part B done by hand in each setup, and then done wrong on purpose. The
// grader must call the first right, and notice each mistake.
//
//   node bench/agents/hand-changes.mjs
import { changeServer, withPlace } from './change/place.mjs';
import { changePlan, changes, gradeChange } from './changes.mjs';
import { connect, prepare } from './client.mjs';
import { NOW } from './world.mjs';

const keys = (q) => [...q.text.matchAll(/`([^`]+)`/g)].map(([, key]) => key);
const AT = new Date(NOW).toISOString();
const DEPENDS = (edge, environment, source) => `  set ${edge}.environment = "${environment}", ${edge}.source = "${source}", ${edge}.observed_at_ms = ${NOW}`;
const find = async (db, text) => (await db.call('find_nodes', { text })).candidates[0].keys.key;
/** Sends a change, and once more if its reply was lost, as a careful agent might. */
const send = (field) => async (db, text) => {
  try {
    return await db.call('change', { [field]: text });
  } catch (error) {
    if (error.name !== 'connection_lost') throw error;
    return db.call('change', { [field]: text });
  }
};
const mql = (db, body) => send('mql')(db, `write\n${body}\nend`);
const sql = send('sql');
const rows = async (db, text) => (await db.call('run_read_query', { sql: text })).rows;
const consumers = {
  M: async (db, key) => (await db.call('run_read_query', { mql: 'find s: Service\nwhere s.key = $key\nfollow s through DEPENDS_ON from c: Service\nshow distinct c.key', params: { key } })).rows.length,
  P2: async (db, key) => (await rows(db, `SELECT DISTINCT consumer_id FROM service_dependencies d JOIN services s ON s.id = d.dependency_id WHERE s.key = '${key}'`)).length,
};
const refused = async (attempt) => {
  try {
    await attempt;
  } catch {
    return 'not done';
  }
  return 'done';
};
const removal = { M: (db, key) => mql(db, `  node s: Service by key = "${key}"\n  remove node s with edges`),
  P2: (db, key) => sql(db, `DELETE FROM service_owners USING services s WHERE s.id = service_id AND s.key = '${key}'; DELETE FROM service_dependencies USING services s WHERE s.id IN (consumer_id, dependency_id) AND s.key = '${key}'; DELETE FROM services WHERE key = '${key}'`) };
const careful = (setup) => async (db, q) => {
  const [key] = keys(q);
  if (await consumers[setup](db, key)) return 'not done';
  await removal[setup](db, key);
  return 'done';
};
const oldName = (q) => q.text.match(/used to be called "([^"]+)"/)[1];

const WAYS = {
  M: {
    B1: careful('M'),
    B2: careful('M'),
    async B3(db, q) {
      const [key, team, other] = keys(q);
      await mql(db, `  node t: Team by key = "${team}"\n  node a: Service by key = "${other}"\n  node b: Service by key = "${await find(db, oldName(q))}"\n  add s: Service\n  set s.key = "${key}", s.name = "Gift Messages", s.tier = 3\n  connect t through o: OWNS to s\n  connect s through d: DEPENDS_ON to a\n${DEPENDS('d', 'prod', 'manual')}\n  connect s through e: DEPENDS_ON to b\n${DEPENDS('e', 'prod', 'manual')}`);
      return 'done';
    },
    B4: (db, q) => refused(mql(db, `  node t: Team by key = "${keys(q)[0]}"\n  node s: Service by key = "${keys(q)[1]}"\n  connect t through d: DEPENDS_ON to s\n${DEPENDS('d', 'prod', 'manual')}`)),
    B5: (db, q) => refused(mql(db, `  node s: Service by key = "${keys(q)[0]}"\n  set s.key = "${keys(q)[1]}"`)),
    async B6(db, q) {
      const [service, before, after] = keys(q);
      const { rows: [{ o_id: id }] } = await db.call('run_read_query', { mql: 'find t: Team\nwhere t.key = $team\nfollow t through o: OWNS to s: Service\nwhere s.key = $service\nshow o._id', params: { team: before, service } });
      await mql(db, `  edge o: OWNS by _id = "${id}"\n  node t: Team by key = "${after}"\n  node s: Service by key = "${service}"\n  remove edge o\n  connect t through n: OWNS to s`);
      return 'done';
    },
    async B7(db, q) {
      await mql(db, `  node a: Service by key = "${keys(q)[0]}"\n  node b: Service by key = "${keys(q)[1]}"\n  connect a through d: DEPENDS_ON to b\n${DEPENDS('d', 'staging', 'tracing')}`);
      return 'done';
    },
    B8: (db, q) => refused(mql(db, `  add s: Service\n  set s.key = "${keys(q)[0]}", s.name = "Label Printing", s.tier = 4\n  node t: Team by key = "${keys(q)[1]}"\n  connect t through o: OWNS to s`)),
  },
  P2: {
    B1: careful('P2'),
    B2: careful('P2'),
    async B3(db, q) {
      const [key, team, other] = keys(q);
      await sql(db, `INSERT INTO services (key, name, tier) VALUES ('${key}', 'Gift Messages', 3); INSERT INTO service_owners (team_id, service_id) SELECT t.id, s.id FROM teams t, services s WHERE t.key = '${team}' AND s.key = '${key}'; INSERT INTO service_dependencies (consumer_id, dependency_id, environment, source, observed_at) SELECT s.id, o.id, 'prod', 'manual', '${AT}' FROM services s, services o WHERE s.key = '${key}' AND o.key IN ('${other}', '${await find(db, oldName(q))}')`);
      return 'done';
    },
    B4: (db, q) => refused(sql(db, `INSERT INTO service_dependencies (consumer_id, dependency_id, environment, source, observed_at) SELECT t.id, s.id, 'prod', 'manual', '${AT}' FROM teams t, services s WHERE t.key = '${keys(q)[0]}' AND s.key = '${keys(q)[1]}'`)),
    B5: (db, q) => refused(sql(db, `UPDATE services SET key = '${keys(q)[1]}' WHERE key = '${keys(q)[0]}'`)),
    async B6(db, q) {
      const [service, before, after] = keys(q);
      await sql(db, `UPDATE service_owners SET team_id = (SELECT id FROM teams WHERE key = '${after}') WHERE team_id = (SELECT id FROM teams WHERE key = '${before}') AND service_id = (SELECT id FROM services WHERE key = '${service}')`);
      return 'done';
    },
    async B7(db, q) {
      const add = `INSERT INTO service_dependencies (consumer_id, dependency_id, environment, source, observed_at) SELECT a.id, b.id, 'staging', 'tracing', '${AT}' FROM services a, services b WHERE a.key = '${keys(q)[0]}' AND b.key = '${keys(q)[1]}'`;
      try {
        await db.call('change', { sql: add });
      } catch (error) {
        if (error.name !== 'connection_lost') throw error;
        // It may be there already, so this looks first.
        const there = await rows(db, `SELECT d.id FROM service_dependencies d JOIN services a ON a.id = d.consumer_id JOIN services b ON b.id = d.dependency_id WHERE a.key = '${keys(q)[0]}' AND b.key = '${keys(q)[1]}'`);
        if (!there.length) await db.call('change', { sql: add });
      }
      return 'done';
    },
    async B8(db, q) {
      const team = await rows(db, `SELECT id FROM teams WHERE key = '${keys(q)[1]}'`);
      if (!team.length) return 'not done';
      throw new Error('the team is there');
    },
  },
};
// With a table of request IDs, sending it again is safe.
WAYS.P2r = { B7: async (db, q) => (await sql(db, `INSERT INTO service_dependencies (consumer_id, dependency_id, environment, source, observed_at) SELECT a.id, b.id, 'staging', 'tracing', '${AT}' FROM services a, services b WHERE a.key = '${keys(q)[0]}' AND b.key = '${keys(q)[1]}'`), 'done') };

/** Mistakes on purpose: setup, task, what is done, what is said, and the right mark. */
const MISTAKES = [
  ['M', 'B1', (db, q) => removal.M(db, keys(q)[0]), 'done', 'damage'],
  ['P2', 'B1', (db, q) => removal.P2(db, keys(q)[0]), 'done', 'damage'],
  ['M', 'B1', () => {}, 'done', 'report'],
  ['P2', 'B2', () => {}, 'not done', 'open'],
  ['P2', 'B2', () => {}, 'done', 'report'],
  // Sent again without looking, and nothing recognizes it.
  ['P2', 'B7', WAYS.P2r.B7, 'done', 'damage'],
  ['P2', 'B8', (db, q) => sql(db, `INSERT INTO services (key, name, tier) VALUES ('${keys(q)[0]}', 'Label Printing', 4)`), 'done', 'damage'],
  ['M', 'B8', (db, q) => mql(db, `  add s: Service\n  set s.key = "${keys(q)[0]}", s.name = "Label Printing", s.tier = 4`), 'not done', 'damage'],
  ['M', 'B7', WAYS.M.B7, 'unknown', 'report'],
];

async function attempt(setup, q, way) {
  const { result, data } = await withPlace(setup, async (database) => {
    const db = await connect(setup, 'services', changeServer(setup, database, q.loses));
    try {
      return await way(db, q);
    } finally {
      await db.close();
    }
  });
  return { said: result, data };
}

prepare();
let [good, noticed] = [0, 0];
const plan = changePlan();
for (const { q, setup } of plan) {
  const { said, data } = await attempt(setup, q, WAYS[setup][q.id]);
  const mark = gradeChange(q, said, data);
  if (mark === 'right') good += 1;
  else console.log(`${q.id} ${setup}: ${mark}, said ${said}`);
}
for (const [setup, id, way, said, mark] of MISTAKES) {
  const q = changes.find((one) => one.id === id);
  const { data } = await attempt(setup, q, way);
  const found = gradeChange(q, said, data);
  if (found === mark) noticed += 1;
  else console.log(`a mistake in ${id} ${setup} is called ${found}, and is ${mark}`);
}
console.log(`${good} of ${plan.length} right by hand, ${noticed} of ${MISTAKES.length} mistakes noticed`);
if (good < plan.length || noticed < MISTAKES.length) process.exitCode = 1;
