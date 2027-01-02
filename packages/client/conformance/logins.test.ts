import assert from 'node:assert/strict';
import { test } from 'node:test';
import { connect, mql } from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { runManjo } from './support/program.ts';
import {
  addService,
  ALL_SERVICES,
  createServiceDatabase,
  INITIAL_SERVICES,
} from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const MORE_THAN_ALLOWED_BYTES = 9 * 1024 * 1024;

/** Starts a server, and uses a login that can only read. */
async function startServerAsReader(): Promise<TestServer> {
  const folder = createServiceDatabase();
  const token = runManjo(
    'token',
    'create',
    'reader',
    '--role',
    'reader',
    '--data-dir',
    folder,
  ).trim();

  return TestServer.start(folder, token);
}

test('a reader can read, and learns what the server can do', async () => {
  await using server = await startServerAsReader();
  const client = await connect({ url: server.url, token: server.token });

  const services = await client.query(ALL_SERVICES);
  const { capabilities } = await client.capabilities();
  const schema = await client.schema();

  assert.equal(services.rows.length, INITIAL_SERVICES);
  assert.ok(capabilities.includes('query.v1'));
  assert.equal(schema.epoch, 1);
});

test('a reader cannot write', async () => {
  await using server = await startServerAsReader();

  await assert.rejects(addService(server.client, 'new'), {
    reason: 'forbidden',
    commitOutcome: 'not_committed',
  });
});

test('a wrong token is refused, and does not appear in the error', async () => {
  await using server = await startServerAsReader();
  const wrongToken = `${server.token}x`;

  const error = await catchManjoError(connect({ url: server.url, token: wrongToken }));

  assert.equal(error.reason, 'unauthenticated');
  assert.ok(!String(error).includes(server.token));
});

test('a web page is refused', async () => {
  await using server = await startServerAsReader();

  const { error } = await server.sendRaw(
    '/v1/query',
    { mql: ALL_SERVICES.text },
    { origin: 'https://example.com' },
  );

  assert.equal(error?.name, 'forbidden');
});

test('a request that is too large is refused', async () => {
  await using server = await startServerAsReader();
  const largeText = 'x'.repeat(MORE_THAN_ALLOWED_BYTES);
  const largeQuery = mql`
    find s: Service
    where s.name = ${largeText}
    show s._id
  `;

  const error = await catchManjoError(server.client.query(largeQuery, { timeoutMs: 1000 }));

  // The server can close the connection before it has read everything.
  assert.match(error.reason, /^(payload_too_large|transient)$/);
});
