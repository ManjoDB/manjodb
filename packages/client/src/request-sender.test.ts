import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Client } from './client.ts';
import { ConnectionLostError, ManjoError, MissingTokenError } from './errors.ts';
import { mql } from './mql.ts';
import {
  answerWith,
  answerWithReceipt,
  breakConnection,
  FakeServer,
  failWith,
  staySilent,
} from './testing/fake-server.ts';

const WRITE = mql`write
  add t: T
end`;
const QUERY = mql`
  find t: T
  show t.a
`;

async function catchManjoError(promise: Promise<unknown>): Promise<ManjoError> {
  try {
    await promise;
  } catch (error) {
    assert.ok(error instanceof ManjoError, String(error));
    return error;
  }

  assert.fail('the request did not fail');
}

test('a write is sent again with the same ID until there is an answer', async () => {
  using server = await FakeServer.start(
    breakConnection(),
    failWith('overloaded', { retry_after_ms: 20 }),
    failWith('writer_busy'),
    answerWithReceipt(),
  );

  const receipt = await server.createClient().write(WRITE);

  const requestIds = server.requests.map((request) => request.body.request_id);
  assert.equal(receipt.commitSequence, 7);
  assert.equal(requestIds.length, 4);
  assert.equal(new Set(requestIds).size, 1);
});

test('the time of a request is for all attempts together', async () => {
  using server = await FakeServer.start(
    failWith('overloaded'),
    failWith('overloaded'),
    answerWithReceipt(),
  );

  await server.createClient().write(WRITE, { timeoutMs: 5000 });

  const [first, second, third] = server.requests.map((request) => Number(request.body.timeout_ms));
  assert.ok(first <= 5000);
  assert.ok(second < first);
  assert.ok(third < second);
});

test('an error that waiting cannot change is not sent again', async () => {
  for (const reason of [
    'unique_violation',
    'idempotency_conflict',
    'budget_exceeded',
    'unauthenticated',
  ]) {
    using server = await FakeServer.start(failWith(reason));

    const error = await catchManjoError(server.createClient().write(WRITE));

    assert.equal(error.reason, reason);
    assert.equal(error.commitOutcome, 'not_committed');
    assert.equal(server.requests.length, 1);
  }
});

test('after a lost connection nobody knows whether a write has happened', async () => {
  using server = await FakeServer.start(breakConnection());

  const error = await catchManjoError(
    server.createClient().write(WRITE, { requestId: 'mine', timeoutMs: 300 }),
  );

  assert.ok(error instanceof ConnectionLostError);
  assert.equal(error.commitOutcome, 'unknown');
  assert.equal(error.requestId, 'mine');
  assert.ok(server.requests.length > 1);
});

test('a refusal says nothing about an earlier attempt that was lost', async () => {
  for (const reason of ['writer_busy', 'unique_violation', 'unauthenticated']) {
    using server = await FakeServer.start(breakConnection(), failWith(reason));

    const error = await catchManjoError(server.createClient().write(WRITE, { timeoutMs: 300 }));

    assert.equal(error.reason, reason);
    assert.equal(error.commitOutcome, 'unknown');
  }
});

test('a write that was only refused has not happened', async () => {
  using server = await FakeServer.start(failWith('writer_busy'));

  const error = await catchManjoError(server.createClient().write(WRITE, { timeoutMs: 300 }));

  assert.equal(error.commitOutcome, 'not_committed');
});

test('a read has no commit outcome', async () => {
  using server = await FakeServer.start(breakConnection());

  const error = await catchManjoError(server.createClient().query(QUERY, { timeoutMs: 200 }));

  assert.equal(error.commitOutcome, 'not_applicable');
});

test('a server that never answers does not hold up the program', async () => {
  using server = await FakeServer.start(staySilent());
  const startedAt = performance.now();

  await catchManjoError(server.createClient().query(QUERY, { timeoutMs: 100 }));

  assert.ok(performance.now() - startedAt < 3000);
});

test('a program can stop a request that is running', async () => {
  using server = await FakeServer.start(staySilent());
  const controller = new AbortController();
  setTimeout(() => controller.abort(new Error('enough')), 50);

  await assert.rejects(server.createClient().query(QUERY, { signal: controller.signal }), /enough/);
});

test('a program can stop the pause between two attempts', async () => {
  using server = await FakeServer.start(failWith('overloaded', { retry_after_ms: 5000 }));
  const signal = AbortSignal.timeout(100);

  await assert.rejects(server.createClient().query(QUERY, { signal }), /timeout/i);
});

test('a request that was stopped before is never sent', async () => {
  using server = await FakeServer.start(answerWithReceipt());
  const signal = AbortSignal.abort(new Error('enough'));

  await assert.rejects(server.createClient().write(WRITE, { signal }), /enough/);

  assert.equal(server.requests.length, 0);
});

test('the token is sent to its own server only', async () => {
  using otherServer = await FakeServer.start(answerWith({}));
  using server = await FakeServer.start((response) => {
    response.writeHead(307, { location: otherServer.url });
    response.end();
  });

  await catchManjoError(server.createClient().query(QUERY, { timeoutMs: 200 }));

  assert.equal(server.requests[0].token, 'Bearer manjo_test');
  assert.equal(otherServer.requests.length, 0);
});

test('a client needs a token', () => {
  assert.throws(() => new Client({ token: ' ' }), MissingTokenError);
});
