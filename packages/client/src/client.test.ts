import assert from 'node:assert/strict';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { test } from 'node:test';
import { after, Client, connect, ManjoError, newRequestId } from './testing.ts';

type Handle = (body: Record<string, unknown>, response: ServerResponse, request: IncomingMessage) => void;
/** A server that answers each request with the next of these, and the last one again and again. */
async function fake(...handles: Handle[]) {
  const seen: { path: string; body: Record<string, unknown>; token: string | undefined }[] = [];
  const server = createServer((request, response) => {
    let text = '';
    request.on('data', (part) => (text += part)).on('end', () => {
      const body = text === '' ? {} : (JSON.parse(text) as Record<string, unknown>);
      seen.push({ path: request.url!, body, token: request.headers.authorization });
      handles[Math.min(seen.length, handles.length) - 1]!(body, response, request);
    });
  });
  await new Promise<void>((ready) => server.listen(0, '127.0.0.1', ready));
  const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
  return { url, seen, client: new Client({ url, token: 'manjo_x\n' }), [Symbol.dispose]: () => (server.closeAllConnections(), server.close()) };
}
const json = (status: number, body: unknown): Handle => (_, response) =>
  response.writeHead(status, { 'content-type': 'application/json' }).end(JSON.stringify(body));
const error = (status: number, name: string, more = {}): Handle =>
  json(status, { error: { code: 'X', name, message: name, commit_outcome: 'not_committed', request_id: null, spans: [], details: {}, ...more } });
const breaks: Handle = (_, response) => void response.destroy();
const RECEIPT = { request_id: 'x', commit_outcome: 'committed', dry_run: false, commit_seq: 7, counts: {}, created: [], row: { a: { $int: '9007199254740993' } } };
const page = (rows: unknown[], cursor: string | null) =>
  json(200, { rows, columns: [], page: { has_more: cursor !== null, cursor, stopped_by: cursor && 'take' }, meta: { commit_seq: 1, examined_edges: 0 } });
const reason = (wanted: string, more: Partial<ManjoError> = {}) => (thrown: unknown) => {
  assert.ok(thrown instanceof ManjoError, String(thrown));
  assert.equal(thrown.reason, wanted);
  for (const [name, value] of Object.entries(more)) assert.deepEqual(thrown[name as keyof ManjoError], value, name);
  return true;
};

test('a write is sent again with the same ID until there is an answer', async () => {
  using server = await fake(breaks, error(429, 'overloaded', { details: { retry_after_ms: 20 } }), error(503, 'writer_busy'), json(200, RECEIPT));
  const receipt = await server.client.write('write\nend', { n: 1 });
  assert.equal(receipt.commitSeq, 7);
  assert.deepEqual(receipt.row, { a: 9007199254740993n });
  const ids = new Set(server.seen.map(({ body }) => body.request_id));
  assert.equal(server.seen.length, 4);
  assert.equal(ids.size, 1);
  assert.match([...ids][0] as string, /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  assert.equal(server.seen[0]!.token, 'Bearer manjo_x');
  // What is left of the time gets less, because waiting counts.
  const times = server.seen.map(({ body }) => body.timeout_ms as number);
  assert.ok(times.every((time, n) => time <= 10_000 && (n === 0 || time < times[n - 1]!)), String(times));
});

test('what waiting does not change is not sent again', async () => {
  for (const name of ['unique_violation', 'idempotency_conflict', 'budget_exceeded', 'storage_failed', 'unauthenticated']) {
    using server = await fake(error(422, name));
    await assert.rejects(server.client.write('write\nend'), reason(name, { commitOutcome: 'not_committed', status: 422 }));
    assert.equal(server.seen.length, 1, name);
  }
});

test('nobody is told that a write did not happen when that is not known', async () => {
  using lost = await fake(breaks);
  await assert.rejects(lost.client.write('write\nend', {}, { timeoutMs: 300, requestId: 'mine' }), reason('transient', { commitOutcome: 'unknown', requestId: 'mine', status: 0 }));
  assert.ok(lost.seen.length > 1);
  // The first may have been written, whatever the second says.
  using busy = await fake(breaks, error(503, 'writer_busy'));
  await assert.rejects(busy.client.write('write\nend', {}, { timeoutMs: 300 }), reason('writer_busy', { commitOutcome: 'unknown' }));
  // Also if the second is refused for good: the first may have been the one that took the name.
  for (const name of ['unique_violation', 'unauthenticated']) {
    using refused = await fake(breaks, error(422, name));
    await assert.rejects(refused.client.write('write\nend', {}, { requestId: 'mine' }), reason(name, { commitOutcome: 'unknown', requestId: 'mine' }));
  }
  using never = await fake(error(503, 'writer_busy'));
  await assert.rejects(never.client.write('write\nend', {}, { timeoutMs: 300 }), reason('writer_busy', { commitOutcome: 'not_committed' }));
  using page_ = await fake((_, response) => void response.end('<html>'));
  await assert.rejects(page_.client.write('write\nend', {}, { timeoutMs: 200 }), reason('transient', { commitOutcome: 'unknown' }));
  using read = await fake(breaks);
  await assert.rejects(read.client.query('x', {}, { timeoutMs: 200 }), reason('transient', { commitOutcome: 'not_applicable' }));
});

test('a request ends with its time and with its signal', async () => {
  using silent = await fake(() => {});
  let began = performance.now();
  await assert.rejects(silent.client.query('x', {}, { timeoutMs: 100 }), reason('transient'));
  assert.ok(performance.now() - began < 3000);
  const stop = new AbortController();
  setTimeout(() => stop.abort(new Error('enough')), 50);
  began = performance.now();
  await assert.rejects(silent.client.query('x', {}, { signal: stop.signal }), /enough/);
  assert.ok(performance.now() - began < 1000);
  const before = silent.seen.length;
  await assert.rejects(silent.client.write('x', {}, { signal: stop.signal }), /enough/);
  assert.equal(silent.seen.length, before, 'it is not sent at all');
  // Also while it waits to try again.
  using busy = await fake(error(429, 'overloaded', { details: { retry_after_ms: 5000 } }));
  await assert.rejects(busy.client.query('x', {}, { signal: AbortSignal.timeout(100) }), /timeout/i);
});

test('pages go on by themselves, also where nothing was found yet', async () => {
  const empty = error(422, 'budget_exceeded', { details: { cursor: 'c2' } });
  using server = await fake(page([{ a: 1 }], 'c1'), empty, page([{ a: 2 }], null));
  const rows = [];
  for await (const { rows: some } of server.client.pages('find t: T\nshow t.a\ntake 1 # one', { x: 'y' })) rows.push(...some);
  assert.deepEqual(rows, [{ a: 1 }, { a: 2 }]);
  assert.deepEqual(server.seen.map(({ body }) => (body.params as Record<string, unknown>).manjo_cursor), [undefined, 'c1', 'c2']);
  assert.equal(server.seen[1]!.body.mql, 'find t: T\nshow t.a\ntake 1 after $manjo_cursor # one');
  using other = await fake(empty, error(422, 'budget_exceeded'));
  await assert.rejects((async () => { for await (const page of other.client.pages('x')) assert.fail(String(page)); })(), reason('budget_exceeded'));
});

test('the document for the next page', () => {
  const next = 'after $manjo_cursor';
  assert.equal(after('find t: T\nshow t.a'), `find t: T\nshow t.a\ntake 100 ${next}`);
  assert.equal(after('find t: T\nshow t.a # take 5\n\n'), `find t: T\nshow t.a # take 5\ntake 100 ${next}`);
  assert.equal(after('find t: T\r\nshow t.a\r\n  take 7\r\n'), `find t: T\r\nshow t.a\r\n  take 7 ${next}\r\n`);
  assert.throws(() => after('show t.a\ntake 7 after $mine'), /after/);
});

test('a token goes to no other place, and is needed', async () => {
  using other = await fake(json(200, {}));
  using server = await fake((_, response) => void response.writeHead(307, { location: other.url }).end());
  await assert.rejects(server.client.query('x', {}, { timeoutMs: 200 }), reason('transient'));
  assert.equal(other.seen.length, 0);
  assert.throws(() => new Client({ token: ' ' }), /token/);
  using newer = await fake(json(200, { server_version: '9', protocol: 'v9', capabilities: [], limits: {} }));
  await assert.rejects(connect({ url: newer.url, token: 'manjo_x' }), reason('unsupported_profile'));
});

test('IDs begin with their time', () => {
  const [first, second] = [newRequestId(1_798_761_600_000), newRequestId(1_798_761_600_001)];
  assert.equal(Number.parseInt(first.replaceAll('-', '').slice(0, 12), 16), 1_798_761_600_000);
  assert.ok(first < second);
  assert.equal(new Set(Array.from({ length: 1000 }, () => newRequestId())).size, 1000);
});

test('a mistake in a parameter names it, and nothing is sent', async () => {
  using server = await fake(json(200, RECEIPT));
  await assert.rejects(server.client.write('x', { age: null as unknown as string }), /`age`/);
  await assert.rejects(server.client.query('x', { big: 2 ** 60 }), /`big`.*bigint/);
  assert.equal(server.seen.length, 0);
});
