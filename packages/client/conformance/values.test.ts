import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  type Client,
  createRequestId,
  float,
  mql,
  type Parameter,
  type Value,
} from '../src/index.ts';
import { createServiceDatabase } from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const LARGEST_EXACT_NUMBER = BigInt(Number.MAX_SAFE_INTEGER);
const LARGEST_INT = 2n ** 63n - 1n;
const SMALLEST_INT = -(2n ** 63n);
const LARGEST_ID = '4503599627370495';
const TOO_LARGE_ID = '18446744073709551615';

const QUERIES = {
  tier: {
    write: 'write\n add s: Service\n set s.key = $key, s.name = "any", s.tier = $value\nend',
    read: 'find s: Service\nwhere s.key = $key\nshow s.tier as stored',
  },
  weight: {
    write: 'write\n add s: Service\n set s.key = $key, s.name = "any", s.weight = $value\nend',
    read: 'find s: Service\nwhere s.key = $key\nshow s.weight as stored',
  },
  name: {
    write: 'write\n add s: Service\n set s.key = $key, s.name = $value\nend',
    read: 'find s: Service\nwhere s.key = $key\nshow s.name as stored',
  },
};

/** Stores a value in the database, and reads it back. */
async function storeAndRead(
  client: Client,
  property: keyof typeof QUERIES,
  value: Parameter,
): Promise<Value> {
  const key = createRequestId();
  const { write, read } = QUERIES[property];

  await client.write({ text: write, parameters: { key, value } });
  const page = await client.query({ text: read, parameters: { key } });

  return page.rows[0].stored;
}

async function reachFrom(client: Client, id: string) {
  return client.reach({
    start: { id },
    steps: [{ direction: 'out', types: ['DEPENDS_ON'] }],
    maxDepth: 1,
  });
}

test('an Int comes back as it was', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  for (const number of [0, -1, Number.MAX_SAFE_INTEGER, Number.MIN_SAFE_INTEGER]) {
    assert.equal(await storeAndRead(server.client, 'tier', number), number);
  }

  for (const number of [
    LARGEST_EXACT_NUMBER + 1n,
    LARGEST_EXACT_NUMBER + 2n,
    LARGEST_INT,
    SMALLEST_INT,
  ]) {
    assert.equal(await storeAndRead(server.client, 'tier', number), number);
  }
});

test('a Float comes back as it was', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  for (const number of [0, 1, -1, 1.5, 1e21, 5e-324, Number.MAX_VALUE, 0.1 + 0.2]) {
    assert.equal(await storeAndRead(server.client, 'weight', float(number)), number);
  }
});

test('a text comes back as it was', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  // The second and third look the same, but are written with different characters.
  const texts = [
    '',
    '\u00e9',
    'e\u0301',
    '🎲',
    'a\u0000b',
    '"\\\n\t',
    '{"$int": "5"}',
    'я'.repeat(200),
  ];

  for (const text of texts) {
    assert.equal(await storeAndRead(server.client, 'name', text), text);
  }
});

test('an Int can become a Float, but never the other way', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  assert.equal(await storeAndRead(server.client, 'weight', 1), 1);
  await assert.rejects(storeAndRead(server.client, 'tier', float(1)), { reason: 'parameter_kind' });
  await assert.rejects(storeAndRead(server.client, 'weight', LARGEST_EXACT_NUMBER + 2n), {
    reason: 'parameter_kind',
  });
});

test('a missing property is null', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  const page = await server.client.query(mql`
    find s: Service
    where s.key = "gateway"
    show s.tier
  `);

  assert.deepEqual(page.rows, [{ s_tier: null }]);
});

test('the largest ID is allowed, and a larger one is not', async () => {
  await using server = await TestServer.start(createServiceDatabase());

  await assert.rejects(reachFrom(server.client, LARGEST_ID), { reason: 'not_found' });
  await assert.rejects(reachFrom(server.client, TOO_LARGE_ID), { reason: 'invalid_id' });
});
