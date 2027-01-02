// Starts a PostgreSQL that holds both worlds. It listens on this computer only,
// needs no password, and holds nothing but invented data.
//
//   node bench/agents/postgres/start.mjs [stop]
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';

import pg from 'pg';

import { world } from '../world.mjs';

const NAME = 'manjodb-agents';
const PORT = 55432;
export const IMAGE = 'postgres:18-alpine';
export const connection = (database, user = 'agent') => ({ host: '127.0.0.1', port: PORT, user, database });

const docker = (...args) => execFileSync('docker', args, { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
const sql = (name) => readFileSync(fileURLToPath(new URL(name, import.meta.url)), 'utf8');

const NODES = { Service: 'services', Team: 'teams', Dataset: 'datasets', Job: 'jobs', Dashboard: 'dashboards' };
const EDGES = {
  DEPENDS_ON: ['service_dependencies', 'consumer_id', 'dependency_id'],
  OWNS: ['service_owners', 'team_id', 'service_id'],
  READS: ['job_reads', 'job_id', 'dataset_id'],
  WRITES: ['job_writes', 'job_id', 'dataset_id'],
  USES: ['dashboard_uses', 'dashboard_id', 'dataset_id'],
};
/** `observed_at_ms` becomes the column `observed_at`. */
const columns = (properties) =>
  Object.entries(properties).map(([name, value]) => (name.endsWith('_ms') ? [name.slice(0, -3), new Date(value).toISOString()] : [name, value]));

export async function connect(database) {
  for (let tries = 0; ; tries++) {
    const client = new pg.Client(connection(database, 'postgres'));
    try {
      await client.connect();
      return client;
    } catch (error) {
      if (tries > 60) throw error;
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
}

async function fill(client, name) {
  const { nodes, edges } = world(name);
  const insert = async (table, fields) => {
    const names = fields.map(([field]) => field).join(', ');
    const places = fields.map((_, i) => `$${i + 1}`).join(', ');
    await client.query(`INSERT INTO ${table} (${names}) VALUES (${places})`, fields.map(([, value]) => value));
  };
  const jobOf = new Map(edges.filter((e) => e.type === 'EXECUTES').map((e) => [e.from, e.to]));
  await client.query('BEGIN');
  for (const { node, type, properties } of nodes) {
    if (type === 'Run') await insert('runs', [['id', node], ['job_id', jobOf.get(node)], ...columns(properties)]);
    else await insert(NODES[type], [['id', node], ...columns(properties)]);
  }
  for (const { edge, type, from, to, properties } of edges) {
    if (type === 'EXECUTES') continue;
    const [table, first, second] = EDGES[type];
    await insert(table, [['id', edge], [first, from], [second, to], ...columns(properties)]);
  }
  await client.query('COMMIT');
  await client.query('ANALYZE');
}

export function stop() {
  docker('rm', '--force', '--volumes', NAME);
}

export async function start() {
  if (docker('ps', '--all', '--quiet', '--filter', `name=^${NAME}$`).trim()) stop();
  docker('run', '--detach', '--name', NAME, '--publish', `127.0.0.1:${PORT}:5432`, '--env', 'POSTGRES_HOST_AUTH_METHOD=trust', IMAGE);
  const server = await connect('postgres');
  const { rows: [{ server_version: version }] } = await server.query('SHOW server_version');
  for (const name of ['services', 'lineage']) await server.query(`CREATE DATABASE ${name}`);
  await server.end();
  for (const name of ['services', 'lineage']) {
    const client = await connect(name);
    await client.query(sql(`${name}.sql`));
    // The login belongs to the whole server, so it is made once.
    await client.query(name === 'services' ? sql('functions.sql') : sql('functions.sql').replace(/CREATE ROLE[^]*?'10s';/, ''));
    await fill(client, name);
    await client.end();
  }
  // Each run of Part B gets a copy of this one, which nobody uses itself.
  const again = await connect('postgres');
  await again.query('CREATE DATABASE services_change');
  await again.end();
  const change = await connect('services_change');
  await change.query(sql('services.sql'));
  await change.query(sql('functions.sql').replace(/CREATE ROLE[^]*?'10s';/, ''));
  await change.query(sql('changes.sql'));
  await fill(change, 'services');
  await change.end();
  return version;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv[2] === 'stop') stop();
  else console.log(`PostgreSQL ${await start()} on port ${PORT}`);
}
