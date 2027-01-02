import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createRequestId } from '../src/index.ts';
import { chooseNewFolder, runManjo } from './support/program.ts';
import {
  addService,
  ALL_SERVICES,
  createServiceDatabase,
  INITIAL_SERVICES,
} from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const ONE_HOUR_MS = 3_600_000;

test('a dry run changes nothing', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  const receipt = await addService(server.client, 'new', { dryRun: true });

  const services = await server.client.query(ALL_SERVICES);
  assert.equal(receipt.commitOutcome, 'not_committed');
  assert.equal(receipt.requestId, undefined);
  assert.equal(services.rows.length, INITIAL_SERVICES);
});

test('the same write sent again gives the same receipt', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const requestId = createRequestId();

  const firstReceipt = await addService(server.client, 'new', { requestId });
  const secondReceipt = await addService(server.client, 'new', { requestId });

  assert.deepEqual(firstReceipt.row, { s_id: '6' });
  assert.deepEqual(secondReceipt, firstReceipt);
  assert.deepEqual(await server.client.lookup(requestId), {
    state: 'committed',
    receipt: firstReceipt,
  });
});

test('another write with the same ID is refused', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const requestId = createRequestId();
  await addService(server.client, 'new', { requestId });

  await assert.rejects(addService(server.client, 'other', { requestId }), {
    reason: 'idempotency_conflict',
    commitOutcome: 'not_committed',
  });
});

test('after `not_committed` a write can never happen', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const requestId = createRequestId();

  const status = await server.client.lookup(requestId);

  assert.deepEqual(status, { state: 'not_committed', receipt: null });
  await assert.rejects(addService(server.client, 'late', { requestId }), {
    reason: 'idempotency_conflict',
  });
});

test('nobody knows what became of a very old write', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  // The server forgets a receipt after 24 hours.
  const oldRequestId = createRequestId(Date.now() - 25 * ONE_HOUR_MS);

  await assert.rejects(addService(server.client, 'old', { requestId: oldRequestId }), {
    reason: 'request_expired',
    commitOutcome: 'unknown',
  });
});

test('a restored database knows the writes of its backup', async () => {
  const original = createServiceDatabase();
  const backup = chooseNewFolder();
  const restored = chooseNewFolder();
  const requestId = createRequestId();

  const originalServer = await TestServer.start(original);
  const receipt = await addService(originalServer.client, 'new', { requestId });
  await originalServer.kill();
  runManjo('backup', 'create', backup, '--data-dir', original);
  runManjo('backup', 'restore', backup, '--to', restored);

  // A backup has no logins, and only the login that wrote can see a receipt.
  const token = runManjo(
    'token',
    'create',
    'admin',
    '--role',
    'writer',
    '--data-dir',
    restored,
  ).trim();
  await using restoredServer = await TestServer.start(restored, token);
  assert.deepEqual(await addService(restoredServer.client, 'new', { requestId }), receipt);
});
