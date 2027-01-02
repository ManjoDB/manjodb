// What one request alone does not show (plan §14.3), with a real server.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { connect, float, ManjoError, newRequestId, type Parameter } from '../src/index.ts';
import { between, copy, type Fault, FAULTS, fixture, manjo, place, raw, serve, type Server } from './harness.ts';

const ADD = 'write\n  add s: Service\n  set s.key = $key, s.name = $name\n  show s._id\nend';
// Two of these can be there at once, so a write that happened twice would show.
const TEAMLESS = 'write\n  add r: Region\n  show r._id\nend';
const ALL = 'find s: Service\nshow s._id, s.key, s.name';
const is = (reason: string, more: Partial<ManjoError> = {}) => (error: unknown) => {
  assert.ok(error instanceof ManjoError, String(error));
  assert.deepEqual([error.reason, ...Object.keys(more).map((name) => error[name as 'status'])], [reason, ...Object.values(more)]);
  return true;
};
const collect = async <R>(pages: AsyncIterable<{ rows: readonly R[] }>) => {
  const all: R[] = [];
  for await (const { rows } of pages) all.push(...rows);
  return all;
};

const at = await fixture('conformance');

test('values come back as they were', async () => {
  await using server = await serve(copy(at));
  const { client } = server;
  const back = async (name: 'tier' | 'weight' | 'name', value: Parameter) => {
    const key = newRequestId();
    const names = name === 'name' ? 's.name = $value' : `s.name = "x", s.${name} = $value`;
    const { row } = await client.write<{ s_value: unknown }>(`write\n  add s: Service\n  set s.key = $key, ${names}\n  show s.${name} as s_value\nend`, { key, value });
    const page = await client.query<{ v: unknown }>(`find s: Service\nwhere s.key = $key and s.${name} = $value\nshow s.${name} as v`, { key, value });
    assert.deepEqual(page.rows, [{ v: row!.s_value }]);
    return row!.s_value;
  };
  const edge = BigInt(Number.MAX_SAFE_INTEGER);
  for (const int of [0n, -1n, edge, -edge, edge + 1n, edge + 2n, -edge - 1n, 2n ** 63n - 1n, -(2n ** 63n)]) {
    const got = await back('tier', int);
    assert.equal(BigInt(got as bigint), int);
    assert.equal(typeof got, int >= -edge && int <= edge ? 'number' : 'bigint', String(int));
  }
  for (const number of [0, 1, -1, 1.5, 1e21, 5e-324, Number.MAX_VALUE, 0.1 + 0.2]) assert.equal(await back('weight', float(number)), number);
  // An Int may go where a Float is expected if that is exact, and never the other way.
  assert.equal(await back('weight', 1), 1);
  await assert.rejects(back('weight', BigInt(Number.MAX_SAFE_INTEGER) + 2n), is('parameter_kind'));
  await assert.rejects(back('tier', float(1)), is('parameter_kind'));
  for (const text of ['', 'é', 'e\u0301', '🎲', 'a\u0000b', '"\\\n\t', '{"$int": "5"}', 'я'.repeat(200), '\u2028']) assert.equal(await back('name', text), text);
  // A property that is missing is there as null, and is not left out.
  const { rows } = await client.query('find s: Service\nwhere s.key = "gateway"\nshow s.tier, s.weight');
  assert.deepEqual(rows, [{ s_tier: null, s_weight: null }]);
  // The largest ID that there can be, and one that cannot.
  const from = (id: string) => client.reach({ start: { id }, steps: [{ direction: 'out', types: ['DEPENDS_ON'] }], maxDepth: 1 });
  await assert.rejects(from('4503599627370495'), is('not_found'));
  await assert.rejects(from('18446744073709551615'), is('invalid_id'));
});

test('pages give each row once', async () => {
  await using server = await serve(copy(at));
  const { client } = server;
  for (let n = 0; n < 40; n++) await client.write(ADD, { key: `k${n}`, name: n % 2 ? 'odd' : 'even' });
  const whole = (await client.query(`${ALL}\ntake 1000`)).rows;
  assert.equal(whole.length, 43);
  for (const take of [1, 7, 42, 43, 44]) assert.deepEqual(await collect(client.pages(`${ALL}\ntake ${take}`)), whole, String(take));
  // One edge at a time. Most steps find nothing, and that is no reason to stop.
  const mql = 'find s: Service\nfollow s through DEPENDS_ON to t: Service\nwhere t.key = $key\nshow t.key';
  assert.deepEqual(await collect(client.pages(mql, { key: 'search' }, { maxExaminedEdges: 1 })), [{ t_key: 'search' }]);
  assert.deepEqual(await collect(client.pages(mql, { key: 'nobody' }, { maxExaminedEdges: 1 })), []);
  // What is written between two pages does not repeat or hide what was there before.
  const seen = [];
  for await (const { rows } of client.pages(`${ALL}\ntake 10`)) {
    seen.push(...rows);
    await client.write(ADD, { key: `new${seen.length}`, name: 'new' });
  }
  assert.deepEqual(seen.filter(({ s_name }) => s_name !== 'new'), whole);
  await assert.rejects(collect(client.pages('find s: Service\nshow distinct s.name\ntake 2')), /distinct/);
});

test('a write can be tried out, sent again, and asked about', async () => {
  await using server = await serve(copy(at));
  const { client } = server;
  const dry = await client.write(ADD, { key: 'new', name: 'x' }, { dryRun: true });
  assert.deepEqual([dry.commitOutcome, dry.dryRun, dry.requestId], ['not_committed', true, undefined]);
  const requestId = newRequestId();
  const first = await client.write(ADD, { key: 'new', name: 'x' }, { requestId });
  assert.deepEqual(first.row, { s_id: '6' });
  assert.equal(first.requestId, requestId);
  assert.deepEqual(await client.write(ADD, { key: 'new', name: 'x' }, { requestId }), first);
  await assert.rejects(client.write(ADD, { key: 'new', name: 'y' }, { requestId }), is('idempotency_conflict', { commitOutcome: 'not_committed', status: 409 }));
  assert.deepEqual(await client.lookup(requestId), { state: 'committed', receipt: first });
  assert.deepEqual(await client.lookup('no-id'), { state: 'unknown', receipt: null });
  const never = newRequestId();
  assert.deepEqual(await client.lookup(never), { state: 'not_committed', receipt: null });
  await assert.rejects(client.write(ADD, { key: 'late', name: 'x' }, { requestId: never }), is('idempotency_conflict'));
});

test('a restored database knows the writes of its backup', async () => {
  const own = copy(at);
  const [kept, lost] = [newRequestId(), newRequestId()];
  const first = await (async () => {
    await using server = await serve(own);
    return await server.client.write(ADD, { key: 'kept', name: 'x' }, { requestId: kept });
  })();
  const [safe, to] = [place(), place()];
  manjo('backup', 'create', safe, '--data-dir', own);
  {
    await using server = await serve(own);
    await server.client.write(ADD, { key: 'lost', name: 'x' }, { requestId: lost });
  }
  manjo('backup', 'restore', safe, '--to', to);
  // Logins are not in a backup, and a receipt belongs to the one that wrote. So it has the same label.
  const token = manjo('token', 'create', 'admin', '--role', 'writer', '--data-dir', to).trim();
  await using server = await serve(to, undefined, token);
  const { client } = server;
  assert.deepEqual(await client.write(ADD, { key: 'kept', name: 'x' }, { requestId: kept }), first);
  // What this one did is gone, so it may run again (RFC-0008).
  assert.equal((await client.write(ADD, { key: 'lost', name: 'x' }, { requestId: lost })).commitOutcome, 'committed');
  assert.equal((await client.query(ALL)).rows.length, 5);
  // Receipts are kept for a day. After that nobody can say whether it has happened.
  const old = newRequestId(Date.now() - 25 * 3_600_000);
  await assert.rejects(client.write(ADD, { key: 'old', name: 'x' }, { requestId: old }), is('request_expired', { commitOutcome: 'unknown' }));
});

/** Looks at far more than it can in the time of a test. */
const endless = (steps = 8) => `find s0: Service\nwhere s0.key = "hub"\n${Array.from({ length: steps }, (_, n) =>
  `follow s${n} through DEPENDS_ON ${n % 2 ? 'to' : 'from'} s${n + 1}: Service\n`).join('')}where s${steps}.name = "nobody"\nshow s0.key`;
/** With a service on which 60 others depend. */
async function busy(): Promise<Server> {
  const server = await serve(copy(at));
  const { row } = await server.client.write(ADD, { key: 'hub', name: 'hub' });
  const lines = Array.from({ length: 60 }, (_, n) => `  add s${n}: Service\n  set s${n}.key = "on-${n}", s${n}.name = "x"\n  connect s${n} through d${n}: DEPENDS_ON to hub`);
  await server.client.write(`write\n  node hub: Service by _id = $id\n${lines.join('\n')}\nend`, { id: row!.s_id as string });
  return server;
}

test('time, places, and a client that leaves', async () => {
  await using server = await busy();
  const { client } = server;
  // The time of a request is for all of its attempts.
  let began = performance.now();
  await assert.rejects(client.query(endless(), {}, { timeoutMs: 20 }), is('deadline_exceeded'));
  assert.ok(performance.now() - began < 2000);
  // Before it is sent, while it runs, and after it was written.
  await assert.rejects(client.write(ADD, { key: 'a', name: 'x' }, { signal: AbortSignal.abort(new Error('no')) }), /no/);
  began = performance.now();
  await assert.rejects(client.query(endless(), {}, { signal: AbortSignal.timeout(30) }), /timeout/i);
  assert.ok(performance.now() - began < 2000);
  const signal = new AbortController();
  const done = await client.write(ADD, { key: 'b', name: 'x' }, { signal: signal.signal });
  signal.abort();
  assert.equal((await client.lookup(done.requestId!)).state, 'committed');

  // More than there are places for. Those that were sent without the client show the errors,
  // and those with it show that waiting a little is enough.
  const write = (n: number, timeout: number) => raw(server, '/v1/write', { request_id: newRequestId(), mql: ADD, params: { key: `w${timeout}-${n}`, name: 'x' }, timeout_ms: timeout });
  const names = new Set<string>();
  for (let round = 0; round < 20 && !(names.has('overloaded') && names.has('writer_busy')); round++) {
    for (const timeout of [3, 5000]) {
      const all = await Promise.all(Array.from({ length: 200 }, (_, n) => write(round * 1000 + n, timeout)));
      for (const { status, json } of all) {
        if (status === 200) continue;
        names.add(json.error.name);
        assert.equal(json.error.commit_outcome, 'not_committed');
        if (json.error.name === 'overloaded') assert.deepEqual([status, json.error.retryable], [429, 'after_backoff']);
        if (json.error.name === 'writer_busy') assert.deepEqual([status, json.error.retryable], [503, 'after_backoff']);
      }
    }
  }
  assert.ok(names.has('overloaded') && names.has('writer_busy'), [...names].join());
  const all = await Promise.all(Array.from({ length: 200 }, (_, n) => client.write(ADD, { key: `c${n}`, name: 'crowd' }, { timeoutMs: 50_000 })));
  assert.equal(new Set(all.map(({ row }) => row!.s_id)).size, 200);
});

test('logins', async () => {
  const own = copy(at);
  const reader = manjo('token', 'create', 'reader', '--role', 'reader', '--data-dir', own).trim();
  await using server = await serve(own);
  const url = `http://127.0.0.1:${server.port}`;
  const client = await connect({ url, token: reader });
  assert.equal((await client.query(ALL)).rows.length, 3);
  const { capabilities, limits } = await client.capabilities();
  assert.ok(capabilities.includes('query.v1') && limits.timeout_ms! >= 10_000);
  const { epoch, schema } = await client.schema();
  assert.deepEqual([epoch, Object.keys((schema as { nodeTypes: object }).nodeTypes)], [1, ['Region', 'Service', 'Team']]);
  await assert.rejects(client.write(TEAMLESS), is('forbidden', { status: 403, commitOutcome: 'not_committed' }));
  await assert.rejects(connect({ url, token: `${reader}x` }), (error: unknown) => is('unauthenticated', { status: 401 })(error) && !String(error).includes(reader));
  // A page of a website, and a body that is too large.
  assert.equal((await raw(server, '/v1/query', { mql: ALL }, { origin: 'https://example.com' })).json.error.name, 'forbidden');
  const large = await raw(server, '/v1/query', { mql: ALL, params: { x: 'x'.repeat(9 << 20) } }).catch((error: unknown) => error);
  // The server may close the connection before it has read all of it.
  if (!(large instanceof Error)) assert.equal((large as { json: { error: { name: string } } }).json.error.name, 'payload_too_large');
  await assert.rejects(client.query(ALL, { x: 'x'.repeat(9 << 20) }, { timeoutMs: 1000 }), (error: unknown) => ['payload_too_large', 'transient'].includes((error as ManjoError).reason));
});

test('whoever still waits when the server stops is told so', { skip: process.platform === 'win32' && 'Windows cannot ask it to' }, async () => {
  const server = await busy();
  const asked = raw(server, '/v1/query', { mql: endless(), timeout_ms: 60_000, max_examined_edges: 2 ** 40 });
  await new Promise((done) => setTimeout(done, 200));
  const ended = server.stop('SIGTERM');
  const { status, json } = await asked;
  // The limit for edges can be the first to end it.
  assert.ok(['cancelled', 'budget_exceeded'].includes(json.error.name), `${status} ${json.error.name}`);
  await ended;
});

test('a server that is killed and started again', async () => {
  const own = copy(at);
  let server = await serve(own);
  const sent: { requestId: string; known: boolean }[] = [];
  for (let round = 0; round < 6; round++) {
    const { client } = server;
    const all = Array.from({ length: 8 }, async () => {
      for (let n = 0; n < 1000; n++) {
        const one = { requestId: newRequestId(), known: false };
        sent.push(one);
        try {
          await client.write(TEAMLESS, {}, { requestId: one.requestId, timeoutMs: 100 });
          one.known = true;
        } catch (error) {
          assert.ok(error instanceof ManjoError);
          assert.deepEqual([error.reason, error.commitOutcome, error.requestId], ['transient', 'unknown', one.requestId]);
          return;
        }
      }
    });
    await new Promise((done) => setTimeout(done, 60 + round * 30));
    await server.stop();
    await Promise.all(all);
    server = await serve(own);
  }
  const { client } = server;
  const regions = async () => (await collect(client.pages('find r: Region\nshow r._id\ntake 1000'))).length;
  let there = 1;
  for (const { requestId, known } of sent) {
    const { state } = await client.lookup(requestId);
    assert.ok(known ? state === 'committed' : ['committed', 'not_committed'].includes(state), state);
    if (state === 'committed') there++;
  }
  assert.equal(await regions(), there);
  assert.ok(sent.length > 100, String(sent.length));
  await server.stop();
});

test('a connection that loses, repeats, cuts, and delays', async () => {
  await using server = await serve(copy(at));
  const happened = new Map<string, number>();
  const choose = (): Fault => {
    const fault = Math.random() < 0.6 ? FAULTS[Math.floor(Math.random() * FAULTS.length)]! : 'none';
    happened.set(fault, (happened.get(fault) ?? 0) + 1);
    return fault;
  };
  using proxy = await between(server, choose);
  const ids = new Map<string, 'committed' | 'not_committed'>();
  const keys = new Set<string>();
  await Promise.all(Array.from({ length: 12 }, async (_, worker) => {
    for (let n = 0; n < 40; n++) {
      const requestId = newRequestId();
      // Some have so little time that they give up in the middle of it.
      const timeoutMs = n % 4 === 0 ? 30 : 30_000;
      try {
        const receipt = await proxy.client.write(TEAMLESS, {}, { requestId, timeoutMs });
        assert.equal(receipt.requestId, requestId);
        ids.set(requestId, 'committed');
      } catch (error) {
        assert.ok(error instanceof ManjoError && error.requestId === requestId, String(error));
        if (error.commitOutcome === 'not_committed') ids.set(requestId, 'not_committed');
        else {
          // Nobody knows. So it asks, over the same connection.
          const { state } = await proxy.client.lookup(requestId, { waitMs: 1000, timeoutMs: 30_000 });
          assert.ok(state === 'committed' || state === 'not_committed', state);
          ids.set(requestId, state);
        }
      }
      if (n % 5 === 0) {
        const key = `${worker}-${n}`;
        await proxy.client.write(ADD, { key, name: 'x' }, { timeoutMs: 30_000 });
        keys.add(key);
        const page = await proxy.client.query('find s: Service\nwhere s.key = $key\nshow s.key', { key }, { timeoutMs: 30_000 });
        assert.deepEqual(page.rows, [{ s_key: key }], 'whoever wrote it sees it');
      }
    }
  }));
  // Copies can still be on their way. None of them may change anything any more.
  await proxy.quiet();
  let there = 1;
  for (const [id, state] of ids) {
    assert.equal((await server.client.lookup(id)).state, state);
    if (state === 'committed') there++;
  }
  assert.equal((await collect(server.client.pages('find r: Region\nshow r._id\ntake 1000'))).length, there);
  assert.equal((await collect(server.client.pages(ALL))).length, 3 + keys.size);
  for (const fault of FAULTS) assert.ok(happened.get(fault)! > 20, `${fault}: ${happened.get(fault)}`);
  assert.ok(there > 300 && ids.size === 480, String(there));
});
