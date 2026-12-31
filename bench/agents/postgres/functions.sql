-- General path functions over graph_nodes and graph_edges, and the login for agents.
-- A step is a direction and one or more edge types: 'in:READS' or 'out:USES,READS'.

CREATE FUNCTION graph_node(node_type text, node_key text) RETURNS bigint
LANGUAGE plpgsql STABLE AS $$
DECLARE found bigint;
BEGIN
  SELECT id INTO found FROM graph_nodes n WHERE n.type = node_type AND n.key = node_key;
  IF found IS NULL THEN
    RAISE EXCEPTION 'there is no % with the key %', node_type, quote_literal(node_key)
      USING HINT = 'Look for it with the tool find_nodes.';
  END IF;
  RETURN found;
END $$;

CREATE FUNCTION graph_steps(steps text[]) RETURNS TABLE (place int, direction text, types text[])
LANGUAGE plpgsql IMMUTABLE AS $$
BEGIN
  IF coalesce(cardinality(steps), 0) = 0 OR EXISTS (
    SELECT FROM unnest(steps) step WHERE step !~ '^(in|out):[A-Z_]+(,[A-Z_]+)*$'
  ) THEN
    RAISE EXCEPTION 'steps are written as ARRAY[''in:READS'', ''out:WRITES'']';
  END IF;
  RETURN QUERY SELECT (ord - 1)::int, split_part(step, ':', 1), string_to_array(split_part(step, ':', 2), ',')
    FROM unnest(steps) WITH ORDINALITY AS s(step, ord);
END $$;

CREATE FUNCTION reach(start_type text, start_key text, steps text[], max_depth int, finish text DEFAULT NULL, edge_has jsonb DEFAULT '{}')
RETURNS TABLE (id bigint, type text, key text, name text, depth int)
LANGUAGE plpgsql STABLE AS $$
#variable_conflict use_column
DECLARE
  start_id bigint := graph_node(start_type, start_key);
  size int := cardinality(steps);
BEGIN
  RETURN QUERY
  WITH RECURSIVE s AS MATERIALIZED (SELECT * FROM graph_steps(steps)),
  walk (node, hops) AS (
    SELECT start_id, 0
    UNION
    SELECT near.node, w.hops + 1
    FROM walk w JOIN s ON s.place = w.hops % size
    CROSS JOIN LATERAL (
      SELECT e.to_id AS node FROM graph_edges e WHERE s.direction = 'out' AND e.from_id = w.node AND e.type = ANY (s.types) AND e.properties @> edge_has
      UNION ALL
      SELECT e.from_id FROM graph_edges e WHERE s.direction = 'in' AND e.to_id = w.node AND e.type = ANY (s.types) AND e.properties @> edge_has
    ) near
    WHERE w.hops < max_depth
  ),
  ends AS (
    SELECT node, hops FROM walk
    UNION ALL
    SELECT near.node, w.hops + 1
    FROM walk w CROSS JOIN LATERAL (SELECT * FROM graph_steps(ARRAY[finish])) f
    CROSS JOIN LATERAL (
      SELECT e.to_id AS node FROM graph_edges e WHERE f.direction = 'out' AND e.from_id = w.node AND e.type = ANY (f.types) AND e.properties @> edge_has
      UNION ALL
      SELECT e.from_id FROM graph_edges e WHERE f.direction = 'in' AND e.to_id = w.node AND e.type = ANY (f.types) AND e.properties @> edge_has
    ) near
    WHERE finish IS NOT NULL AND w.hops % size = 0 AND w.hops < max_depth
  )
  SELECT n.id, n.type, n.key, n.name, min(x.hops)
  FROM ends x JOIN graph_nodes n ON n.id = x.node
  WHERE x.node <> start_id
  GROUP BY n.id, n.type, n.key, n.name
  ORDER BY min(x.hops), n.id;
END $$;
COMMENT ON FUNCTION reach IS 'Every node that is reached from one node, with the smallest number of hops. The steps repeat in order, finish is one more step that can end a way after any number of whole rounds, and edge_has are values that every edge on the way must have';

CREATE FUNCTION shortest_path(
  start_type text, start_key text, target_type text, target_key text,
  steps text[], max_depth int, finish text DEFAULT NULL, edge_has jsonb DEFAULT '{}'
) RETURNS TABLE (hop int, type text, key text, name text, edge_type text, edge_id bigint)
LANGUAGE plpgsql STABLE AS $$
#variable_conflict use_column
DECLARE
  target bigint := graph_node(target_type, target_key);
  size int := cardinality(steps);
  -- What has been seen: a node, its place in the round, and how it was reached.
  nodes bigint[] := ARRAY[graph_node(start_type, start_key)];
  places int[] := ARRAY[0];
  before int[] := ARRAY[0];
  edges bigint[] := ARRAY[NULL::bigint];
  kinds text[] := ARRAY[NULL::text];
  first int := 1;
  last int := 1;
  at int;
  r record;
  way int[] := '{}';
BEGIN
  PERFORM graph_steps(steps);
  IF finish IS NOT NULL THEN PERFORM graph_steps(ARRAY[finish]); END IF;
  <<search>>
  FOR depth IN 0 .. max_depth - 1 LOOP
    FOR r IN
      SELECT f.i, e.id, e.type, s.ends, CASE s.direction WHEN 'out' THEN e.to_id ELSE e.from_id END AS node
      FROM generate_series(first, last) AS f(i)
      JOIN (
        SELECT place, direction, types, false AS ends FROM graph_steps(steps)
        UNION ALL
        SELECT 0, g.direction, g.types, true FROM graph_steps(ARRAY[coalesce(finish, 'in:NONE')]) g WHERE finish IS NOT NULL
      ) s ON s.place = depth % size
      JOIN graph_edges e ON e.type = ANY (s.types) AND e.properties @> edge_has
        AND CASE s.direction WHEN 'out' THEN e.from_id ELSE e.to_id END = nodes[f.i]
      ORDER BY f.i, e.id
    LOOP
      IF r.node = target THEN
        nodes := nodes || r.node; before := before || r.i; edges := edges || r.id; kinds := kinds || r.type;
        at := cardinality(nodes);
        EXIT search;
      END IF;
      CONTINUE WHEN r.ends OR EXISTS (
        SELECT FROM unnest(nodes, places) AS seen(node, place)
        WHERE seen.node = r.node AND seen.place = (depth + 1) % size
      );
      nodes := nodes || r.node; places := places || (depth + 1) % size;
      before := before || r.i; edges := edges || r.id; kinds := kinds || r.type;
    END LOOP;
    first := last + 1;
    last := cardinality(nodes);
    EXIT WHEN first > last;
  END LOOP;
  WHILE at > 0 LOOP
    way := at || way;
    at := before[at];
  END LOOP;
  RETURN QUERY
  SELECT (w.ord - 1)::int, n.type, n.key, n.name, kinds[w.i], edges[w.i]
  FROM unnest(way) WITH ORDINALITY AS w(i, ord) JOIN graph_nodes n ON n.id = nodes[w.i]
  ORDER BY w.ord;
END $$;
COMMENT ON FUNCTION shortest_path IS 'One shortest way between two nodes, one row for each node on it. No rows if there is none within max_depth hops';

CREATE ROLE agent LOGIN;
ALTER ROLE agent SET default_transaction_read_only = on;
ALTER ROLE agent SET statement_timeout = '10s';
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE ON SCHEMA public TO agent;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO agent;
