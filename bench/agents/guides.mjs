// What the owner of the data would tell an agent about it. `describe_schema`
// returns it. The facts are the same for both databases, and the hints on the
// language are about equally long.
//
//   node bench/agents/guides.mjs <services|lineage> <manjodb|postgres>
import { pathToFileURL } from 'node:url';

const FACTS = {
  services: `Services depend on other services, and teams own services.
- If a service fails, the services that depend on it are affected, and those that depend on them, and so on.
- One pair of services can have several dependency records, from different environments (prod, staging, dev) and sources (manifest, tracing, manual).
- A service can have no owner, or two. The tier goes from 1, the most important, to 4, and can be missing.
- Many services and teams had other names before: see old_names. What a service does is in about.`,
  lineage: `Jobs read datasets and write datasets, and dashboards use datasets. Each run belongs to one job.
- If a dataset is wrong, so may be what is downstream: the jobs that read it, the datasets that they write, the jobs that read those, and so on, and every dashboard that uses one of these datasets.
- The key of a dataset starts with its stage: raw, clean, daily, monthly, or features.
- A run has a status, succeeded or failed, and the time when it started.
- Some datasets, jobs, and dashboards had other names before: see old_names. What they hold is in about.`,
};

const HINTS = {
  manjodb: {
    services: `DEPENDS_ON goes from the consumer to the service that it needs. So what is affected by X is found against the direction: \`reach\` with {"direction": "in", "types": ["DEPENDS_ON"]}. What X needs is found with "out".
To count only some records on the way, \`reach\` does not help. Ask with \`run_read_query\` for one hop at a time:
find x: Service
where x.key = "some-key"
follow x through d: DEPENDS_ON from c: Service
where d.environment = "prod"
show distinct c.key
Times are in milliseconds since 1970, UTC.`,
    lineage: `READS and WRITES go from the job to the dataset, USES from the dashboard to the dataset, and EXECUTES from the run to the job.
Downstream of a dataset: \`reach\` with the steps {"direction": "in", "types": ["READS"]} and {"direction": "out", "types": ["WRITES"]}. With "finish": {"direction": "in", "types": ["USES"]} it finds the dashboards too, and "ends_at": ["finish"] gives only them. One stage is two hops, so use a large max_depth, such as 30.
Upstream of a dataset: the steps "in" WRITES and then "out" READS.
For runs use \`run_read_query\`:
find r: Run
where r.status = "failed"
follow r through EXECUTES to j: Job
show j.key, r.key, r.started_at_ms
Times are in milliseconds since 1970, UTC.`,
  },
  postgres: {
    services: `In graph_edges, DEPENDS_ON goes from the consumer to the service that it needs. So what is affected by X is found against the direction:
SELECT * FROM reach('Service', 'some-key', ARRAY['in:DEPENDS_ON'], 30);
What X needs is found with 'out:DEPENDS_ON'.
To count only some records on the way, write the recursion yourself. UNION, not UNION ALL, stops at cycles:
WITH RECURSIVE affected(id) AS (
  SELECT id FROM services WHERE key = 'some-key'
  UNION
  SELECT d.consumer_id FROM affected a JOIN service_dependencies d ON d.dependency_id = a.id
  WHERE d.environment = 'prod'
)
SELECT s.key FROM affected JOIN services s USING (id) WHERE s.key <> 'some-key';`,
    lineage: `In graph_edges, READS and WRITES go from the job to the dataset, USES from the dashboard to the dataset, and EXECUTES from the run to the job.
Everything downstream of a dataset, with the dashboards:
SELECT * FROM reach('Dataset', 'some-key', ARRAY['in:READS', 'out:WRITES'], 30, 'in:USES');
Add WHERE type = 'Dashboard' for only them. One stage is two hops, so use a large max_depth.
Upstream of a dataset: ARRAY['in:WRITES', 'out:READS'].
The way from a dataset to a dashboard, one row for each node:
SELECT * FROM shortest_path('Dataset', 'some-key', 'Dashboard', 'other-key', ARRAY['in:READS', 'out:WRITES'], 30, 'in:USES');
For runs join runs and jobs on runs.job_id = jobs.id. Times have a time zone.`,
  },
};

export const guide = (world, database) => `${FACTS[world]}\n\n${HINTS[database][world]}\n`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.stdout.write(guide(process.argv[2], process.argv[3]));
