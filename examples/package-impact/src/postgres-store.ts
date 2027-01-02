import type { Pool, PoolClient } from 'pg';
import { z } from 'zod';
import type { Package, PackageList } from './package-list.ts';
import type { Impact, ImportSummary, PackageStore } from './package-store.ts';

const MOST_SEARCH_RESULTS = 30;
const LONGEST_CHAIN = 32;

const packageSchema = z.object({
  key: z.string(),
  name: z.string(),
  version: z.string(),
  registry: z.enum(['npm', 'cargo', 'ours']),
});

const reachedPackageSchema = packageSchema.extend({
  depth: z.int(),
  /** The package that this one needs, on a shortest way. The start has none. */
  needed_key: z.string().nullable(),
});

const countSchema = z.object({ count: z.int() });

type ReachedPackage = z.output<typeof reachedPackageSchema>;

const FIND_PACKAGES = `
  SELECT key, name, version, registry
  FROM packages
  WHERE position(lower($1) in lower(name)) > 0
  ORDER BY lower(name) = lower($1) DESC, starts_with(lower(name), lower($1)) DESC, name, version
  LIMIT $2`;

const FIND_IMPACT = `
  WITH RECURSIVE reached (key, depth) AS (
    SELECT key, 0 FROM packages WHERE key = $1
    UNION
    SELECT dependencies.from_key, reached.depth + 1
    FROM reached
    JOIN dependencies ON dependencies.to_key = reached.key
    WHERE reached.depth < $2
  ),
  nearest AS (
    SELECT key, min(depth) AS depth FROM reached GROUP BY key
  ),
  steps AS (
    SELECT DISTINCT ON (nearest.key) nearest.key, nearest.depth, previous.key AS needed_key
    FROM nearest
    LEFT JOIN dependencies ON dependencies.from_key = nearest.key
    LEFT JOIN nearest AS previous
      ON previous.key = dependencies.to_key AND previous.depth = nearest.depth - 1
    ORDER BY nearest.key, previous.key NULLS LAST
  )
  SELECT packages.key, name, version, registry, steps.depth, steps.needed_key
  FROM steps
  JOIN packages ON packages.key = steps.key
  ORDER BY steps.depth, packages.key`;

const ADD_PACKAGES = `
  INSERT INTO packages
  SELECT * FROM unnest($1::text[], $2::text[], $3::text[], $4::text[])
  ON CONFLICT DO NOTHING`;
const REMOVE_PACKAGES = 'DELETE FROM packages WHERE key <> ALL ($1)';

const ADD_DEPENDENCIES = `
  INSERT INTO dependencies
  SELECT * FROM unnest($1::text[], $2::text[])
  ON CONFLICT DO NOTHING`;
const REMOVE_DEPENDENCIES = `
  DELETE FROM dependencies
  WHERE (from_key, to_key) NOT IN (SELECT * FROM unnest($1::text[], $2::text[]))`;

/** Keeps the packages in PostgreSQL. */
export class PostgresStore implements PackageStore {
  private readonly pool: Pool;

  constructor(pool: Pool) {
    this.pool = pool;
  }

  async findPackages(text: string): Promise<Package[]> {
    const result = await this.pool.query(FIND_PACKAGES, [text, MOST_SEARCH_RESULTS]);

    return z.array(packageSchema).parse(result.rows);
  }

  async findImpact(key: string): Promise<Impact | undefined> {
    // One step more than we show tells us whether there is something beyond the longest chain.
    const result = await this.pool.query(FIND_IMPACT, [key, LONGEST_CHAIN + 1]);
    const [start, ...others] = z.array(reachedPackageSchema).parse(result.rows);
    if (!start) {
      return undefined;
    }

    const reachedByKey = new Map([start, ...others].map((item) => [item.key, item]));
    const affected = others.filter((item) => item.depth <= LONGEST_CHAIN);

    return {
      package: packageSchema.parse(start),
      affected: affected.map((item) => ({
        package: packageSchema.parse(item),
        chain: createChain(item, reachedByKey),
      })),
      isComplete: affected.length === others.length,
    };
  }

  async countPackages(): Promise<number> {
    const result = await this.pool.query('SELECT count(*)::int AS count FROM packages');

    return countSchema.parse(result.rows[0]).count;
  }

  async importPackages(list: PackageList): Promise<ImportSummary> {
    const connection = await this.pool.connect();

    try {
      await connection.query('BEGIN');
      const summary = await replaceEverything(connection, list);
      await connection.query('COMMIT');
      return summary;
    } catch (error) {
      await connection.query('ROLLBACK');
      throw error;
    } finally {
      connection.release();
    }
  }
}

// Goes back from a package to the start, one needed package at a time.
function createChain(item: ReachedPackage, reachedByKey: Map<string, ReachedPackage>): Package[] {
  const chain: Package[] = [];
  let current: ReachedPackage | undefined = item;

  while (current) {
    chain.unshift(packageSchema.parse(current));
    current = reachedByKey.get(current.needed_key ?? '');
  }

  return chain;
}

async function replaceEverything(
  connection: PoolClient,
  { packages, dependencies }: PackageList,
): Promise<ImportSummary> {
  const keys = packages.map((item) => item.key);
  const names = packages.map((item) => item.name);
  const versions = packages.map((item) => item.version);
  const registries = packages.map((item) => item.registry);
  const fromKeys = dependencies.map((item) => item.from);
  const toKeys = dependencies.map((item) => item.to);

  const removedLinks = await connection.query(REMOVE_DEPENDENCIES, [fromKeys, toKeys]);
  const removed = await connection.query(REMOVE_PACKAGES, [keys]);
  const added = await connection.query(ADD_PACKAGES, [keys, names, versions, registries]);
  const addedLinks = await connection.query(ADD_DEPENDENCIES, [fromKeys, toKeys]);

  return {
    addedPackages: added.rowCount ?? 0,
    removedPackages: removed.rowCount ?? 0,
    addedDependencies: addedLinks.rowCount ?? 0,
    removedDependencies: removedLinks.rowCount ?? 0,
  };
}
