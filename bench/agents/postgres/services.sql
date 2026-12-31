-- The world `services`, as a careful team would keep it. IDs are unique across tables.
CREATE TABLE teams (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, name text NOT NULL, old_names text, about text
);
CREATE TABLE services (
  id bigint PRIMARY KEY, key text NOT NULL UNIQUE, name text NOT NULL, old_names text, about text,
  tier integer
);
CREATE TABLE service_owners (
  id bigint PRIMARY KEY,
  team_id bigint NOT NULL REFERENCES teams, service_id bigint NOT NULL REFERENCES services
);
CREATE TABLE service_dependencies (
  id bigint PRIMARY KEY,
  consumer_id bigint NOT NULL REFERENCES services, dependency_id bigint NOT NULL REFERENCES services,
  environment text NOT NULL, source text NOT NULL, observed_at timestamptz NOT NULL
);
CREATE INDEX ON service_owners (team_id, service_id);
CREATE INDEX ON service_owners (service_id, team_id);
CREATE INDEX ON service_dependencies (consumer_id, dependency_id);
CREATE INDEX ON service_dependencies (dependency_id, consumer_id);

COMMENT ON TABLE services IS 'The services that we run';
COMMENT ON COLUMN services.key IS 'The short name that everything uses';
COMMENT ON COLUMN services.old_names IS 'Earlier names, one on each line';
COMMENT ON COLUMN services.tier IS '1 is the most important, 4 the least. Can be missing';
COMMENT ON TABLE teams IS 'The teams that own services';
COMMENT ON TABLE service_owners IS 'Which team owns which service. A service can have no owner, or two';
COMMENT ON TABLE service_dependencies IS 'One row for each record that a consumer needs a dependency. One pair can have several records';
COMMENT ON COLUMN service_dependencies.consumer_id IS 'The service that needs the other. It is affected if the other fails';
COMMENT ON COLUMN service_dependencies.dependency_id IS 'The service that is needed';
COMMENT ON COLUMN service_dependencies.environment IS 'prod, staging, or dev';
COMMENT ON COLUMN service_dependencies.source IS 'manifest, tracing, or manual';

CREATE VIEW graph_nodes AS
  SELECT id, 'Service' AS type, key, name, old_names, about FROM services
  UNION ALL SELECT id, 'Team', key, name, old_names, about FROM teams;
CREATE VIEW graph_edges AS
  SELECT id, 'DEPENDS_ON' AS type, consumer_id AS from_id, dependency_id AS to_id,
    jsonb_build_object('environment', environment, 'source', source) AS properties FROM service_dependencies
  UNION ALL SELECT id, 'OWNS', team_id, service_id, '{}' FROM service_owners;
COMMENT ON VIEW graph_nodes IS 'Services and teams together, for reach() and shortest_path()';
COMMENT ON VIEW graph_edges IS 'DEPENDS_ON goes from the consumer to the dependency, and OWNS from the team to the service';
