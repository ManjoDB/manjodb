// The reference tasks in MQL and the path API, written as an application would.
//
// `db.query` returns the rows of one query, fetching further pages if there are
// any. `db.reach` and `db.shortestPath` send one request. Rows are arrays.
//
// `client` names work done here on finished results: `distinct`, `subtract`,
// `count`, `group`, `latest`, or `filter`. `wholeType` marks a task that
// fetches all of a type to do it. Both are reported beside the result of gate P1.

const by = (type, key, value) => ({ type, key, value });
const step = (direction, ...types) => ({ direction, types });
const distinct = (rows) => [...new Map(rows.map((row) => [JSON.stringify(row), row])).values()];
const subtract = (rows, others) => {
  const gone = new Set(others.map(([key]) => key));
  return rows.filter(([key]) => !gone.has(key));
};

const service = (key) => by('Service', 'key', key);
const dataset = (key) => by('Dataset', 'key', key);

/** Services that depend on this one within `max_depth`, or that it depends on. */
const spread = (db, key, direction, max_depth) =>
  db.reach({
    start: service(key),
    steps: [step(direction, 'DEPENDS_ON')],
    max_depth,
    show: { nodes: { Service: ['key'] } },
  });
const keyed = ({ results, objects }) =>
  results.map(({ node, depth, path }) => ({ key: objects.nodes[node].properties.key, type: objects.nodes[node].type, depth, path }));

const OWNERS_OF_CONSUMERS = `find service: Service
where service.key = $service
follow service through DEPENDS_ON from consumer: Service
where consumer._id != service._id
follow consumer through OWNS from owner: Team
show consumer.key, owner.key
take 1000`;

/** The services that depend on one through exactly `n` `prod` records. */
const prodChain = (n) => {
  const hops = Array.from({ length: n }, (_, i) => `follow s${i} through d${i + 1}: DEPENDS_ON from s${i + 1}: Service
where d${i + 1}.environment = "prod"`);
  return `find s0: Service\nwhere s0.key = $service\n${hops.join('\n')}\nwhere s${n}._id != s0._id\nshow s${n}.key\ntake 1000`;
};

const PAST_10_DATASETS = 21;
const LINEAGE = { steps: [step('in', 'READS'), step('out', 'WRITES')], finish: step('in', 'USES'), max_depth: PAST_10_DATASETS };

export const tasks = {
  'D1-01': {
    run: (db, params) => db.query('find s: Service\nwhere s.key = $service\nshow s.name, s.tier', params),
  },
  'D1-02': {
    run: async (db, { service }) => keyed(await spread(db, service, 'in', 1)).map(({ key }) => [key]),
  },
  'D1-03': {
    run: (db, params) =>
      db.query(
        `find service: Service
where service.key = $service
follow service through d: DEPENDS_ON from consumer: Service
show consumer.key, d.environment, d.source, d.observed_at_ms
take 1000`,
        params,
      ),
  },
  'D1-04': {
    client: ['distinct'],
    run: async (db, params) => distinct(await db.query(OWNERS_OF_CONSUMERS, params)),
  },
  'D1-05': {
    client: ['subtract'],
    run: async (db, { service }) => {
      const consumers = keyed(await spread(db, service, 'in', 1)).map(({ key }) => [key]);
      return subtract(consumers, await db.query(OWNERS_OF_CONSUMERS, { service }));
    },
  },
  'D1-06': {
    run: async (db, { service }) => keyed(await spread(db, service, 'in', 6)).map(({ key, depth }) => [key, depth]),
  },
  'D1-07': {
    run: async (db, { service }) => keyed(await spread(db, service, 'in', 6)).map(({ key, path }) => [key, path.edges]),
  },
  'D1-08': {
    run: async (db, { service: key }) => {
      const found = await db.reach({
        start: service(key),
        steps: [step('in', 'DEPENDS_ON')],
        finish: step('in', 'OWNS'),
        ends_at: ['finish'],
        max_depth: 7,
        show: { nodes: { Team: ['key'] } },
      });
      return keyed(found).map(({ key }) => [key]);
    },
  },
  'D1-09': {
    client: ['count'],
    run: async (db, { service }) => [[(await spread(db, service, 'in', 6)).results.length]],
  },
  'D1-10': {
    // `reach` cannot test a property of an edge, so this asks for each length.
    client: ['distinct'],
    run: async (db, params) => {
      const found = [];
      for (let n = 1; n <= 6; n++) found.push(...(await db.query(prodChain(n), params)));
      return distinct(found);
    },
  },
  'D1-11': {
    run: async (db, { service }) => keyed(await spread(db, service, 'out', 6)).map(({ key, depth }) => [key, depth]),
  },
  'D1-12': {
    run: async (db, { service: from, dependency }) => {
      const { path } = await db.shortestPath({
        start: service(from),
        target: service(dependency),
        steps: [step('out', 'DEPENDS_ON')],
        max_depth: 6,
      });
      return path ? [[path.edges]] : [];
    },
  },
  'D1-13': {
    run: async (db, { service: key }) => {
      const { path } = await db.shortestPath({
        start: service(key),
        target: service(key),
        steps: [step('out', 'DEPENDS_ON')],
        min_depth: 1,
        max_depth: 6,
      });
      return path ? [[path.edges]] : [];
    },
  },
  'D1-14': {
    run: (db, params) =>
      db.query(
        `find consumer: Service
follow consumer through d: DEPENDS_ON to dependency: Service
where d.observed_at_ms < $before
show consumer.key, dependency.key, d.source, d.observed_at_ms
take 1000`,
        params,
      ),
  },
  'D1-15': {
    client: ['distinct'],
    run: async (db, params) =>
      distinct(
        await db.query(
          `find team: Team
where team.key = $team
follow team through OWNS to service: Service
follow service through DEPENDS_ON from consumer: Service
follow consumer through OWNS from other: Team
where other._id != team._id
show consumer.key, service.key, other.key
take 1000`,
          params,
        ),
      ),
  },

  'D2-01': {
    run: async (db, { dataset: key }) => {
      const found = await db.reach({
        start: dataset(key),
        steps: [step('in', 'READS', 'USES')],
        max_depth: 1,
        show: { nodes: { Job: ['key'], Dashboard: ['key'] } },
      });
      return keyed(found).map(({ type, key }) => [type, key]);
    },
  },
  'D2-02': {
    client: ['distinct'],
    run: async (db, params) =>
      distinct(
        await db.query(
          `find source: Dataset
where source.key = $dataset
follow source through READS from first: Job
follow first through WRITES to middle: Dataset
follow middle through READS from second: Job
follow second through WRITES to last: Dataset
show first.key, middle.key, second.key, last.key
take 1000`,
          params,
        ),
      ),
  },
  'D2-03': {
    run: async (db, { dataset: key }) => {
      const found = await db.reach({
        start: dataset(key),
        ...LINEAGE,
        show: { nodes: { Dataset: ['key'], Job: ['key'], Dashboard: ['key'] } },
      });
      // A stage is a job and what it writes: hops 1 and 2, 3 and 4, and so on.
      return keyed(found).map(({ type, key, depth }) => [type, key, Math.floor((type === 'Job' ? depth + 1 : depth) / 2)]);
    },
  },
  'D2-04': {
    run: async (db, { dataset: key, dashboard }) => {
      const target = by('Dashboard', 'key', dashboard);
      const { path } = await db.shortestPath({ start: dataset(key), target, ...LINEAGE });
      return path ? [[path.edges]] : [];
    },
  },
  'D2-05': {
    run: async (db, { dashboard }) => {
      // Only a dashboard has USES, so the first step begins there and then follows READS.
      const found = await db.reach({
        start: by('Dashboard', 'key', dashboard),
        steps: [step('out', 'USES', 'READS'), step('in', 'WRITES')],
        ends_at: [1],
        max_depth: PAST_10_DATASETS,
        show: { nodes: { Dataset: ['key'] } },
      });
      return keyed(found).map(({ key }) => [key]);
    },
  },
  'D2-06': {
    run: (db, params) =>
      db.query(
        `find data: Dataset
where data.key = $dataset
follow data through WRITES from job: Job
follow job through EXECUTES from run: Run
where run.status = "failed" and run.started_at_ms >= $since
show distinct job.key, run.key, run.started_at_ms
take 1000`,
        params,
      ),
  },
  'D2-07': {
    client: ['latest'],
    run: async (db, params) => {
      const runs = await db.query(
        `find data: Dataset
where data.key = $dataset
follow data through WRITES from job: Job
follow job through EXECUTES from run: Run
show distinct job.key, run.key, run.status, run.started_at_ms
take 1000`,
        params,
      );
      const latest = new Map();
      for (const [job, , , at] of runs) latest.set(job, Math.max(at, latest.get(job) ?? -Infinity));
      return runs.filter(([job, , , at]) => latest.get(job) === at);
    },
  },
  'D2-08': {
    client: ['filter'],
    run: async (db, params) => {
      const jobs = await db.query(
        'find run: Run\nwhere run.key = $run\nfollow run through EXECUTES to job: Job\nshow job.key',
        params,
      );
      if (jobs.length === 0) return [];
      const found = await db.reach({
        start: by('Job', 'key', jobs[0][0]),
        steps: [step('out', 'WRITES'), step('in', 'READS', 'USES')],
        ends_at: [2],
        max_depth: PAST_10_DATASETS + 1,
        show: { nodes: { Dashboard: ['key'] } },
      });
      return keyed(found).filter(({ type }) => type === 'Dashboard').map(({ key }) => [key]);
    },
  },
  'D2-09': {
    client: ['distinct', 'group'],
    wholeType: true,
    run: async (db) => {
      const written = distinct(await db.query('find d: Dataset\nfollow d through WRITES from j: Job\nshow d.key, j.key\ntake 1000'));
      const jobs = Map.groupBy(written, ([key]) => key);
      return written.filter(([key]) => jobs.get(key).length > 1);
    },
  },
  'D2-10': {
    client: ['subtract'],
    wholeType: true,
    run: async (db) => {
      const all = await db.query('find d: Dataset\nshow d.key\ntake 1000');
      return subtract(all, await db.query('find d: Dataset\nfollow d through WRITES from j: Job\nshow d.key\ntake 1000'));
    },
  },
  'D2-11': {
    client: ['subtract'],
    wholeType: true,
    run: async (db) => {
      const all = await db.query('find d: Dataset\nshow d.key\ntake 1000');
      const read = await db.query('find d: Dataset\nfollow d through READS from j: Job\nshow d.key\ntake 1000');
      const used = await db.query('find d: Dataset\nfollow d through USES from b: Dashboard\nshow d.key\ntake 1000');
      return subtract(subtract(all, read), used);
    },
  },
  'D2-12': {
    client: ['distinct'],
    run: async (db) =>
      distinct(
        await db.query(`find job: Job
follow job through WRITES to output: Dataset
follow job through READS to input: Dataset
where input._id = output._id
show job.key, output.key
take 1000`),
      ),
  },
};
