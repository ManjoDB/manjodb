import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NoNextPageError, type Row } from '../src/index.ts';
import { collectRows } from './support/helpers.ts';
import { addService, ALL_SERVICES, createServiceDatabase } from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const DEPENDENTS_OF =
  'find s: Service\nfollow s through DEPENDS_ON to t: Service\nwhere t.key = $key\nshow t.key';

async function startServerWithManyServices(): Promise<TestServer> {
  const server = await TestServer.start(createServiceDatabase());
  for (let number = 0; number < 40; number++) {
    await addService(server.client, `service-${number}`);
  }

  return server;
}

test('pages of any size give each row once', async () => {
  await using server = await startServerWithManyServices();
  const wholeResult = await server.client.query(`${ALL_SERVICES}\ntake 1000`);

  for (const pageSize of [1, 7, 42, 43, 44]) {
    const rows = await collectRows(server.client.pages(`${ALL_SERVICES}\ntake ${pageSize}`));
    assert.deepEqual(rows, wholeResult.rows);
  }
});

test('a page that looks at only one edge still gets to the end', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const options = { maxExaminedEdges: 1 };

  const found = await collectRows(server.client.pages(DEPENDENTS_OF, { key: 'search' }, options));
  const notFound = await collectRows(
    server.client.pages(DEPENDENTS_OF, { key: 'nobody' }, options),
  );

  assert.deepEqual(found, [{ t_key: 'search' }]);
  assert.deepEqual(notFound, []);
});

test('a write between two pages neither repeats nor hides a row', async () => {
  await using server = await startServerWithManyServices();
  const before = await server.client.query(`${ALL_SERVICES}\ntake 1000`);
  const seenRows: Row[] = [];

  for await (const page of server.client.pages(`${ALL_SERVICES}\ntake 10`)) {
    seenRows.push(...page.rows);
    await addService(server.client, `new-${seenRows.length}`);
  }

  const oldRows = seenRows.filter((row) => !String(row.s_key).startsWith('new-'));
  assert.deepEqual(oldRows, before.rows);
});

test('a distinct result has only one page', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const query = 'find s: Service\nshow distinct s.name\ntake 2';

  await assert.rejects(collectRows(server.client.pages(query)), NoNextPageError);
});
