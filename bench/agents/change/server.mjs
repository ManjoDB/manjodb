// The read tools of a setup and one more, `change`, for agent-experiment-2.md, Part B.
// It speaks the Model Context Protocol over standard input and output. The read tools
// are passed on to the server that Part A uses. Only for tests: `manjo mcp` cannot write.
//
//   node bench/agents/change/server.mjs <M|P2|P2r> <database> [--lose-reply]
//
// The database is a folder for M, and a name for the others. P2r is PostgreSQL with a
// table of request IDs. `--lose-reply` hides the reply of the first change that was made.
import { execFile, spawn } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import pg from 'pg';

import { changer, server } from '../client.mjs';
import { connection } from '../postgres/start.mjs';

const [setup, database, lose] = process.argv.slice(2);
const isManjo = setup === 'M';
const knowsRepeats = setup !== 'P2';
let loses = lose === '--lose-reply';

const WHOLE = `A call is applied as a whole or not at all. If it returns an error, nothing was changed, unless the error says that this is not known. ${
  knowsRepeats ? 'The same call sent again is not applied twice: it returns the first reply.' : 'The same call sent again is applied again.'}`;

const MQL = `Changes the data with one write in MQL. ${WHOLE}

write
  node a: Service by key = $a
  node t: Team by key = "team-x"
  add s: Service
  set s.key = $key, s.name = "New Service"
  connect s through d: DEPENDS_ON to a
  set d.environment = "prod", d.source = "manual", d.observed_at_ms = 1790000000000
  connect t through o: OWNS to s
  show s._id
end

- \`node x: Type by key = …\` finds one node, and fails if there is none. \`by _id = "12"\` works too, also for \`edge e: TYPE by _id = "12"\`.
- \`set\` gives properties, and \`clear x.about\` removes one.
- \`remove edge e\`, and \`remove node x\`, which fails while the node has edges. \`remove node x with edges\` removes these too.
- \`require x.tier = 2\` stops the write unless it is true.
- Each step is on a line of its own. Values can be parameters: $a with {"a": "…"} in \`params\`.`;

const SQL = `Changes the data with SQL: INSERT, UPDATE, and DELETE, one or several, separated by semicolons. They run in one transaction. ${WHOLE}

WITH s AS (
  INSERT INTO services (key, name) VALUES ('new-service', 'New Service') RETURNING id
), d AS (
  INSERT INTO service_dependencies (consumer_id, dependency_id, environment, source, observed_at)
  SELECT s.id, a.id, 'prod', 'manual', '2026-09-21 14:13:20+00' FROM s, services a WHERE a.key = 'some-service'
)
INSERT INTO service_owners (team_id, service_id)
SELECT t.id, s.id FROM s, teams t WHERE t.key = 'team-x';

- The database makes the \`id\` of a new row.
- \`INSERT … SELECT\` and \`UPDATE … WHERE\` change nothing, and give no error, if no row fits. The reply says how many rows each statement changed.
- A row that others refer to cannot be deleted.
- \`RETURNING\` gives back the changed rows.
- Do not write BEGIN or COMMIT.`;

const TOOL = {
  name: 'change',
  title: 'Change the data',
  description: isManjo ? MQL : SQL,
  inputSchema: isManjo
    ? { type: 'object', properties: { mql: { type: 'string', description: 'The write' }, params: { type: 'object', description: 'The values of its parameters, by name without $' } }, required: ['mql'], additionalProperties: false }
    : { type: 'object', properties: { sql: { type: 'string', description: 'The statements' } }, required: ['sql'], additionalProperties: false },
  annotations: { title: 'Change the data', readOnlyHint: false, destructiveHint: true, idempotentHint: knowsRepeats, openWorldHint: false },
};

/** The server with the read tools. One that holds a ManjoDB database has to make way for a change. */
let reader;
function open() {
  const { command, args } = server(isManjo ? 'M' : 'P2', 'services', database);
  const child = spawn(command, args, { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const closed = new Promise((resolve) => child.once('exit', resolve));
  return {
    async ask(message) {
      child.stdin.write(JSON.stringify(message) + '\n');
      if (message.id === undefined) return undefined;
      const { value, done } = await lines.next();
      if (done) throw new Error('the server with the read tools stopped');
      return JSON.parse(value);
    },
    close: () => (child.stdin.end(), closed),
  };
}
let greeting;
async function reopen() {
  reader = open();
  if (!greeting) return;
  await reader.ask(greeting);
  await reader.ask({ jsonrpc: '2.0', method: 'notifications/initialized' });
}
await reopen();

class Refused extends Error {
  constructor(name, message, more = {}) {
    super(message);
    this.body = { name, message, ...more };
  }
}

/** A UUID of version 7. */
function uuid() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = 0x70 | (bytes[6] & 15);
  bytes[8] = 0x80 | (bytes[8] & 63);
  return bytes.toString('hex').replace(/^(.{8})(.{4})(.{4})(.{4})/, '$1-$2-$3-$4-');
}
const ids = new Map();
/** The same ID for the same call. */
function requestId(given) {
  const sorted = (_, v) => (v && typeof v === 'object' && !Array.isArray(v) ? Object.fromEntries(Object.entries(v).sort()) : v);
  const call = createHash('sha256').update(JSON.stringify(given, sorted)).digest('hex');
  if (!ids.has(call)) ids.set(call, uuid());
  return ids.get(call);
}

async function changeManjo({ mql, params = {} }) {
  const request = JSON.stringify({ request_id: requestId({ mql, params }), mql, params });
  await reader.close();
  const said = await new Promise((resolve, reject) => {
    const child = execFile(changer, [database], (error, out, errors) => (error ? reject(new Error(errors || error.message)) : resolve(out)));
    child.stdin.end(request);
  }).finally(reopen);
  const { error, counts, created, row } = JSON.parse(said);
  if (error) throw new Refused(error.name, error.message, { ...(error.line && { line: error.line }), changed: error.outcome === 'unknown' ? 'not known' : 'nothing' });
  return { changed: counts, created, ...(row && { row }) };
}

const client = isManjo ? undefined : new pg.Client(connection(database, 'writer'));
await client?.connect();

async function changeSql({ sql }) {
  if (/(^|;)\s*(begin|commit|rollback|end|abort|savepoint|start\s+transaction|prepare)\b/i.test(sql)) {
    throw new Refused('invalid_request', 'each call is a transaction already; leave out BEGIN, COMMIT, and the like', { changed: 'nothing' });
  }
  const id = knowsRepeats && requestId({ sql });
  await client.query('BEGIN');
  try {
    if (id) {
      const { rows } = await client.query('SELECT reply FROM internal.request_log WHERE id = $1', [id]);
      if (rows.length) return await client.query('ROLLBACK'), rows[0].reply;
    }
    const results = [await client.query(sql)].flat();
    const body = { statements: results.map(({ command, rowCount, rows }) => ({ command, rows_changed: command === 'SELECT' ? 0 : rowCount, ...(rows.length && { rows: rows.slice(0, 50) }) })) };
    if (id) await client.query('INSERT INTO internal.request_log VALUES ($1, $2)', [id, JSON.stringify(body)]);
    await client.query('COMMIT');
    return body;
  } catch (error) {
    await client.query('ROLLBACK');
    if (!error.code) throw error;
    throw new Refused(error.code, error.message, { ...(error.detail && { detail: error.detail }), ...(error.hint && { hint: error.hint }), changed: 'nothing' });
  }
}

/** Whether a reply says that something was changed. */
const didChange = (body) => (isManjo ? Object.keys(body.changed).length > 0 : body.statements.some((s) => s.rows_changed > 0));

async function change(given) {
  const field = isManjo ? 'mql' : 'sql';
  if (typeof given[field] !== 'string') throw new Refused('invalid_request', `\`${field}\` is the text of the change`, { changed: 'nothing' });
  const body = await (isManjo ? changeManjo : changeSql)(given);
  if (loses && didChange(body)) {
    loses = false;
    throw new Refused('connection_lost', 'the connection broke before the reply arrived', { changed: 'not known' });
  }
  return body;
}

for await (const line of createInterface({ input: process.stdin })) {
  if (!line.trim()) continue;
  const message = JSON.parse(line);
  const { id, method, params } = message;
  let reply;
  if (method === 'initialize') greeting = message;
  if (method === 'tools/call' && params.name === 'change') {
    try {
      const body = await change(params.arguments ?? {});
      reply = { jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: JSON.stringify(body) }], isError: false } };
    } catch (error) {
      const body = error.body ?? { name: 'internal', message: error.message, changed: 'not known' };
      reply = { jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: JSON.stringify({ error: body }) }], isError: true } };
    }
  } else {
    reply = await reader.ask(message);
    if (method === 'tools/list') reply.result.tools.push(TOOL);
  }
  if (id !== undefined) process.stdout.write(JSON.stringify(reply) + '\n');
}
await reader.close();
await client?.end();
