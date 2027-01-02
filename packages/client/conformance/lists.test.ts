// Runs the shared examples of spec/corpus/sync through the client.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { z } from 'zod';
import type { Client } from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { copyDatabase, readSpecJson } from './support/program.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import { syncExampleSchema } from './support/shared-examples.ts';
import { TestServer } from './support/test-server.ts';

const syncCaseSchema = z.object({
  name: z.string(),
  request: z.record(z.string(), z.unknown()),
  expect: z.object({
    error: z.string().optional(),
    counts: z.looseObject({}).optional(),
    after: z.array(z.object({ mql: z.string(), rows: z.array(z.unknown()) })).default([]),
  }),
});

type SyncCase = z.output<typeof syncCaseSchema>;

const { cases } = z
  .object({ cases: z.array(syncCaseSchema) })
  .parse(readSpecJson('corpus/sync/cases.json'));

function canBeSentByClient(example: SyncCase): boolean {
  return syncExampleSchema.safeParse(example.request).success;
}

async function checkWithoutClient(server: TestServer, example: SyncCase): Promise<void> {
  const answer = await server.sendRaw('/v1/sync', { ...example.request, dry_run: true });

  assert.ok(example.expect.error, `the client cannot send a correct request: ${example.name}`);
  assert.equal(answer.error?.name, example.expect.error, example.name);
}

async function checkWithClient(client: Client, { name, request, expect }: SyncCase): Promise<void> {
  const lists = syncExampleSchema.parse(request);

  if (expect.error) {
    const error = await catchManjoError(client.sync(lists));
    assert.equal(error.reason, expect.error, name);
    assert.equal(error.commitOutcome, 'not_committed', name);
    return;
  }

  const receipt = await client.sync(lists);
  assert.deepEqual(receipt.counts, { nodes: {}, edges: {}, ...expect.counts }, name);
  await checkRows(client, expect.after);
}

async function checkRows(client: Client, after: SyncCase['expect']['after']): Promise<void> {
  for (const { mql: text, rows } of after) {
    const page = await client.query({ text, parameters: {} });
    const count = await client.count({ text, parameters: {} });

    assert.deepEqual(page.rows, toClientValues(rows), text);
    assert.equal(count, rows.length, text);
  }
}

// The examples write a Float as the protocol does. The client gives a plain number.
function toClientValues(rows: unknown[]): unknown {
  const text = JSON.stringify(rows).replaceAll(/\{"\$float":"([^"]*)"\}/g, (_, number) => {
    return String(Number(number));
  });

  return JSON.parse(text);
}

test('every shared example of `sync` does what the specification says', async () => {
  const databaseFolder = await createSharedDatabase('corpus/sync');

  for (const example of cases) {
    await using server = await TestServer.start(copyDatabase(databaseFolder));

    if (canBeSentByClient(example)) {
      await checkWithClient(server.client, example);
    } else {
      await checkWithoutClient(server, example);
    }
  }
});

test('the same lists sent again change nothing', async () => {
  await using server = await TestServer.start(await createSharedDatabase('corpus/sync'));
  const lists = { nodes: { Team: { key: 'key', rows: [{ key: 'new', name: 'New' }] } } };

  const first = await server.client.sync(lists);
  const second = await server.client.sync(lists);

  assert.equal(first.counts.nodes.Team.created, 1);
  assert.deepEqual(second.counts, { nodes: {}, edges: {} });
  assert.equal(second.commitSequence, first.commitSequence);
});
