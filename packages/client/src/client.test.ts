import assert from 'node:assert/strict';
import { test } from 'node:test';
import { connect } from './client.ts';
import { InvalidValueError, NoNextPageError, UnsupportedProtocolError } from './errors.ts';
import {
  answerWith,
  answerWithPage,
  answerWithReceipt,
  FakeServer,
  failWith,
} from './testing/fake-server.ts';
import type { Row } from './values.ts';

const QUERY = 'find t: T\nshow t.a\ntake 1';

async function collectRows(pages: AsyncIterable<{ rows: Row[] }>): Promise<Row[]> {
  const allRows: Row[] = [];
  for await (const page of pages) {
    allRows.push(...page.rows);
  }

  return allRows;
}

test('pages continues after a page that found nothing', async () => {
  using server = await FakeServer.start(
    answerWithPage([{ a: 1 }], 'first-cursor'),
    failWith('budget_exceeded', { cursor: 'second-cursor' }),
    answerWithPage([{ a: 2 }], null),
  );

  const rows = await collectRows(server.createClient().pages(QUERY, { name: 'x' }));

  assert.deepEqual(rows, [{ a: 1 }, { a: 2 }]);
  assert.deepEqual(
    server.requests.map((request) => request.body.params),
    [
      { name: 'x' },
      { name: 'x', manjo_cursor: 'first-cursor' },
      { name: 'x', manjo_cursor: 'second-cursor' },
    ],
  );
});

test('pages reports an error that has no cursor', async () => {
  using server = await FakeServer.start(failWith('budget_exceeded'));

  await assert.rejects(collectRows(server.createClient().pages(QUERY)), {
    reason: 'budget_exceeded',
  });
});

test('pages reports a query that cannot be continued', async () => {
  const page = { has_more: true, cursor: null, stopped_by: 'take' };
  using server = await FakeServer.start(
    answerWith({ rows: [], columns: [], page, meta: { commit_seq: 1, examined_edges: 0 } }),
  );

  await assert.rejects(collectRows(server.createClient().pages(QUERY)), NoNextPageError);
});

test('a wrong parameter is named, and nothing is sent', async () => {
  using server = await FakeServer.start(answerWithReceipt());
  const client = server.createClient();

  await assert.rejects(client.write('any', { age: null as unknown as string }), /`age`/);
  await assert.rejects(client.query('any', { big: 2 ** 60 }), InvalidValueError);

  assert.equal(server.requests.length, 0);
});

test('a server with another protocol is refused', async () => {
  using server = await FakeServer.start(answerWith({ protocol: 'v9' }));

  await assert.rejects(connect({ url: server.url, token: 'manjo_test' }), UnsupportedProtocolError);
});
