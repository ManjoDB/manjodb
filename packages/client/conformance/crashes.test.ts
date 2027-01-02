import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type Client, createRequestId, ManjoError } from '../src/index.ts';
import { collectRows, runAtTheSameTime, wait } from './support/helpers.ts';
import {
  ADD_REGION,
  ALL_REGIONS,
  createServiceDatabase,
  INITIAL_REGIONS,
} from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const CRASHES = 6;
const WRITERS = 8;

interface SentWrite {
  requestId: string;
  isConfirmed: boolean;
}

/** Writes without a pause until the test says stop. */
async function keepWriting(
  client: Client,
  sentWrites: SentWrite[],
  stopSignal: AbortSignal,
): Promise<void> {
  while (!stopSignal.aborted) {
    const sentWrite: SentWrite = { requestId: createRequestId(), isConfirmed: false };
    sentWrites.push(sentWrite);

    try {
      await client.write(ADD_REGION, { requestId: sentWrite.requestId, timeoutMs: 100 });
      sentWrite.isConfirmed = true;
    } catch (error) {
      // The server is gone, or too busy. Later we ask it what became of this write.
      assert.ok(error instanceof ManjoError, String(error));
    }
  }
}

/** Asks what became of each write, and counts those that have happened. */
async function countCommittedWrites(client: Client, sentWrites: SentWrite[]): Promise<number> {
  let committedWrites = 0;
  for (const { requestId, isConfirmed } of sentWrites) {
    const { state } = await client.lookup(requestId);
    assert.ok(state === 'committed' || (state === 'not_committed' && !isConfirmed), state);

    if (state === 'committed') {
      committedWrites++;
    }
  }

  return committedWrites;
}

test('after a crash, the server knows exactly which writes have happened', async () => {
  const folder = createServiceDatabase();
  const sentWrites: SentWrite[] = [];

  for (let crash = 0; crash < CRASHES; crash++) {
    await using server = await TestServer.start(folder);
    const stop = new AbortController();
    const writers = runAtTheSameTime(WRITERS, () =>
      keepWriting(server.client, sentWrites, stop.signal),
    );

    await wait(60 + crash * 30);
    await server.kill();
    stop.abort();
    await writers;
  }

  await using server = await TestServer.start(folder);
  const committedWrites = await countCommittedWrites(server.client, sentWrites);
  const regions = await collectRows(server.client.pages(ALL_REGIONS));
  assert.equal(regions.length, INITIAL_REGIONS + committedWrites);
  assert.ok(sentWrites.length > 100, `only ${sentWrites.length} writes`);
});
