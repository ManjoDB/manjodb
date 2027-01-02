CREATE TABLE IF NOT EXISTS packages (
  key text PRIMARY KEY,
  name text NOT NULL,
  version text NOT NULL,
  registry text NOT NULL CHECK (registry IN ('npm', 'cargo', 'ours'))
);

CREATE TABLE IF NOT EXISTS dependencies (
  from_key text NOT NULL REFERENCES packages ON DELETE CASCADE,
  to_key text NOT NULL REFERENCES packages ON DELETE CASCADE,
  PRIMARY KEY (from_key, to_key)
);

-- "Who needs this package?" starts at the other end.
CREATE INDEX IF NOT EXISTS dependencies_to_key ON dependencies (to_key);
