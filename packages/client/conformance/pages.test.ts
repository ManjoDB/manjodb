import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mql, type MqlQuery, NoNextPageError, type Row } from '../src/index.ts';
import { collectRows } from './support/helpers.ts';
import { addService, ALL_SERVICES, createServiceDatabase } from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

function createServicesQuery(pageSize: number): MqlQuery {
  // `take` needs a number in the text, and does not accept a parameter.
  return { text: `find s: Service\nshow s._id, s.key\ntake ${pageSize}`, parameters: {} };
}

function createDependencyQuery(key: string): MqlQuery {
  return mql`
    find s: Service
    follow s through DEPENDS_ON to t: Service
    where t.key = ${key}
    show t.key
  `;
}

async function startServerWithManyServices(): Promise<TestServer> {
  const server = await TestServer.start(createServiceDatabase());
  for (let number = 0; number < 40; number++) {
    await addService(server.client, `service-${number}`);
  }

  return server;
}

test('pages of any size give each row once', async () => {
  await using server = await startServerWithManyServices();
  const wholeResult = await server.client.query(ALL_SERVICES);

  for (const pageSize of [1, 7, 42, 43, 44]) {
    const rows = await collectRows(server.client.pages(createServicesQuery(pageSize)));
    assert.deepEqual(rows, wholeResult.rows);
  }
});

test('a page that looks at only one edge still gets to the end', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const options = { maxExaminedEdges: 1 };

  const searchQuery = createDependencyQuery('search');
  const found = await collectRows(server.client.pages(searchQuery, options));
  const nobodyQuery = createDependencyQuery('nobody');
  const notFound = await collectRows(server.client.pages(nobodyQuery, options));

  assert.deepEqual(found, [{ t_key: 'search' }]);
  assert.deepEqual(notFound, []);
});

test('a write between two pages neither repeats nor hides a row', async () => {
  await using server = await startServerWithManyServices();
  const before = await server.client.query(ALL_SERVICES);
  const seenRows: Row[] = [];

  for await (const page of server.client.pages(createServicesQuery(10))) {
    seenRows.push(...page.rows);
    await addService(server.client, `new-${seenRows.length}`);
  }

  const oldRows = seenRows.filter((row) => !String(row.s_key).startsWith('new-'));
  assert.deepEqual(oldRows, before.rows);
});

test('a distinct result has only one page', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const query = mql`
    find s: Service
    show distinct s.name
    take 2
  `;

  await assert.rejects(collectRows(server.client.pages(query)), NoNextPageError);
});
