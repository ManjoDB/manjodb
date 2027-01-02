-- What a careful team adds so that programs can change the world `services`: IDs that
-- the database makes, and a login that may change rows but no tables. `request_log` is
-- only used by the setup that recognizes a repeated call.
CREATE SEQUENCE ids START 100001;
ALTER TABLE teams ALTER COLUMN id SET DEFAULT nextval('ids');
ALTER TABLE services ALTER COLUMN id SET DEFAULT nextval('ids');
ALTER TABLE service_owners ALTER COLUMN id SET DEFAULT nextval('ids');
ALTER TABLE service_dependencies ALTER COLUMN id SET DEFAULT nextval('ids');
CREATE SCHEMA internal;
CREATE TABLE internal.request_log (id text PRIMARY KEY, reply jsonb NOT NULL);
DO $$ BEGIN
  IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'writer') THEN
    CREATE ROLE writer LOGIN;
    ALTER ROLE writer SET statement_timeout = '10s';
  END IF;
END $$;
GRANT SELECT, INSERT, UPDATE, DELETE ON teams, services, service_owners, service_dependencies TO writer;
GRANT SELECT ON graph_nodes, graph_edges TO writer;
GRANT USAGE ON SEQUENCE ids TO writer;
GRANT USAGE ON SCHEMA public, internal TO writer;
GRANT SELECT, INSERT ON internal.request_log TO writer;
