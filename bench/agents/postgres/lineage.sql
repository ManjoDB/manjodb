-- The world `lineage`, as a careful team would keep it. IDs are unique across tables.
CREATE TABLE datasets (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, name text NOT NULL, old_names text, about text
);
CREATE TABLE jobs (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, name text NOT NULL, old_names text, about text
);
CREATE TABLE dashboards (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, name text NOT NULL, old_names text, about text
);
CREATE TABLE runs (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, job_id bigint NOT NULL REFERENCES jobs,
  status text NOT NULL, started_at timestamptz NOT NULL
);
CREATE TABLE job_reads (
  id bigint PRIMARY KEY, job_id bigint NOT NULL REFERENCES jobs, dataset_id bigint NOT NULL REFERENCES datasets
);
CREATE TABLE job_writes (
  id bigint PRIMARY KEY, job_id bigint NOT NULL REFERENCES jobs, dataset_id bigint NOT NULL REFERENCES datasets
);
CREATE TABLE dashboard_uses (
  id bigint PRIMARY KEY, dashboard_id bigint NOT NULL REFERENCES dashboards, dataset_id bigint NOT NULL REFERENCES datasets
);
CREATE INDEX ON runs (job_id, started_at);
CREATE INDEX ON job_reads (job_id, dataset_id);
CREATE INDEX ON job_reads (dataset_id, job_id);
CREATE INDEX ON job_writes (job_id, dataset_id);
CREATE INDEX ON job_writes (dataset_id, job_id);
CREATE INDEX ON dashboard_uses (dashboard_id, dataset_id);
CREATE INDEX ON dashboard_uses (dataset_id, dashboard_id);

COMMENT ON TABLE datasets IS 'Tables of data. The key starts with the stage: raw, clean, daily, monthly, or features';
COMMENT ON COLUMN datasets.old_names IS 'Earlier names, one on each line';
COMMENT ON TABLE jobs IS 'Programs that read some datasets and write another';
COMMENT ON COLUMN jobs.old_names IS 'Earlier names, one on each line';
COMMENT ON TABLE dashboards IS 'Pages with figures for people';
COMMENT ON COLUMN dashboards.old_names IS 'Earlier names, one on each line';
COMMENT ON TABLE runs IS 'Each time that a job ran';
COMMENT ON COLUMN runs.status IS 'succeeded or failed';
COMMENT ON TABLE job_reads IS 'Which job reads which dataset';
COMMENT ON TABLE job_writes IS 'Which job writes which dataset';
COMMENT ON TABLE dashboard_uses IS 'Which dashboard shows data from which dataset';

CREATE VIEW graph_nodes AS
  SELECT id, 'Dataset' AS type, key, name, old_names, about FROM datasets
  UNION ALL SELECT id, 'Job', key, name, old_names, about FROM jobs
  UNION ALL SELECT id, 'Dashboard', key, name, old_names, about FROM dashboards
  UNION ALL SELECT id, 'Run', key, NULL, NULL, NULL FROM runs;
CREATE VIEW graph_edges AS
  SELECT id, 'READS' AS type, job_id AS from_id, dataset_id AS to_id, '{}'::jsonb AS properties FROM job_reads
  UNION ALL SELECT id, 'WRITES', job_id, dataset_id, '{}' FROM job_writes
  UNION ALL SELECT id, 'USES', dashboard_id, dataset_id, '{}' FROM dashboard_uses
  UNION ALL SELECT id, 'EXECUTES', id, job_id, '{}' FROM runs;
COMMENT ON VIEW graph_nodes IS 'Datasets, jobs, dashboards, and runs together, for reach() and shortest_path()';
COMMENT ON VIEW graph_edges IS 'READS and WRITES go from the job to the dataset, USES from the dashboard to the dataset, and EXECUTES from the run to the job';
