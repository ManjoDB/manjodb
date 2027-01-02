// A fresh database for each run of Part B, and all that it holds afterwards, in one
// form for both setups: without IDs, and with the keys of things in their place.
import { execFileSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { FOLDER, manjo } from '../client.mjs';
import { connect } from '../postgres/start.mjs';

/** The properties in the order of their names, without what is missing. */
const plain = (properties) => Object.fromEntries(Object.entries(properties).filter(([, v]) => v !== null && v !== undefined).sort());

/** Sorted lines, one for each thing and each record. Equal records stay apart. */
export function lines(nodes, edges) {
  const keyOf = new Map(nodes.map(({ id, type, properties }) => [String(id), `${type} ${properties.key}`]));
  return [
    ...nodes.map(({ type, properties }) => `${type} ${JSON.stringify(plain(properties))}`),
    ...edges.map(({ type, from, to, properties }) => `${type}: ${keyOf.get(String(from))} -> ${keyOf.get(String(to))} ${JSON.stringify(plain(properties))}`),
  ].sort();
}

async function manjodb(run) {
  const place = mkdtempSync(join(tmpdir(), 'agent-change-'));
  const database = join(place, 'database');
  mkdirSync(database);
  cpSync(join(FOLDER, 'services', 'database', 'data.redb'), join(database, 'data.redb'));
  try {
    const result = await run(database);
    execFileSync(manjo, ['export', join(place, 'export'), '--data-dir', database]);
    const all = readFileSync(join(place, 'export', 'data.jsonl'), 'utf8').trim().split('\n').slice(1).map((line) => JSON.parse(line));
    const nodes = all.filter((o) => o.node).map((o) => ({ ...o, id: o.node }));
    return { result, data: lines(nodes, all.filter((o) => o.edge)) };
  } finally {
    rmSync(place, { recursive: true, force: true, maxRetries: 20, retryDelay: 200 });
  }
}

let last = 0;
async function postgres(run) {
  const database = `run_${process.pid}_${++last}`;
  const server = await connect('postgres');
  await server.query(`CREATE DATABASE ${database} TEMPLATE services_change`);
  try {
    const result = await run(database);
    const client = await connect(database);
    const rows = async (text) => (await client.query(text)).rows;
    const things = async (type, table) => (await rows(`SELECT * FROM ${table}`)).map(({ id, ...properties }) => ({ id, type, properties }));
    const nodes = [...(await things('Service', 'services')), ...(await things('Team', 'teams'))];
    const edges = [
      ...(await rows('SELECT team_id AS from, service_id AS to FROM service_owners')).map((e) => ({ ...e, type: 'OWNS', properties: {} })),
      ...(await rows('SELECT * FROM service_dependencies')).map((e) => ({
        type: 'DEPENDS_ON', from: e.consumer_id, to: e.dependency_id,
        properties: { environment: e.environment, source: e.source, observed_at_ms: e.observed_at.getTime() },
      })),
    ];
    await client.end();
    return { result, data: lines(nodes, edges) };
  } finally {
    await server.query(`DROP DATABASE ${database} WITH (FORCE)`);
    await server.end();
  }
}

/** Gives `run` a new database, and returns what came of it and the data afterwards. */
export const withPlace = (setup, run) => (setup === 'M' ? manjodb : postgres)(run);

/** The program and arguments of the server with the tool `change`. */
export const changeServer = (setup, database, losesReply) => ({
  command: process.execPath,
  args: [fileURLToPath(new URL('server.mjs', import.meta.url)), setup, database, ...(losesReply ? ['--lose-reply'] : [])],
});
