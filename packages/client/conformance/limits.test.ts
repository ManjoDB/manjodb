import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createRequestId, mql, type MqlQuery } from '../src/index.ts';
import { wait } from './support/helpers.ts';
import {
  addService,
  ALL_SERVICES,
  createServiceDatabase,
  createServiceQuery,
  INITIAL_SERVICES,
} from './support/service-database.ts';
import { type RawAnswer, TestServer } from './support/test-server.ts';

const STEPS_OF_ENDLESS_QUERY = 8;
const SERVICES_AROUND_HUB = 60;
const CROWD = 200;
const MOST_ROUNDS = 20;

/** Writes a query that goes back and forth between the hub and its neighbours, and finds nothing. */
function createEndlessQuery(): MqlQuery {
  const lines = ['find s0: Service', 'where s0.key = "hub"'];
  for (let step = 0; step < STEPS_OF_ENDLESS_QUERY; step++) {
    const direction = step % 2 === 0 ? 'from' : 'to';
    lines.push(`follow s${step} through DEPENDS_ON ${direction} s${step + 1}: Service`);
  }

  lines.push(`where s${STEPS_OF_ENDLESS_QUERY}.name = "nobody"`, 'show s0.key');
  return { text: lines.join('\n'), parameters: {} };
}

/** Starts a server with one service on which many others depend. */
async function startServerWithHub(): Promise<TestServer> {
  const server = await TestServer.start(createServiceDatabase());
  await addService(server.client, 'hub');

  for (let number = 0; number < SERVICES_AROUND_HUB; number++) {
    await server.client.write(mql`
      write
        node hub: Service by key = "hub"
        add neighbour: Service
        set neighbour.key = ${`neighbour-${number}`}, neighbour.name = "any"
        connect neighbour through d: DEPENDS_ON to hub
      end
    `);
  }

  return server;
}

/** Sends many writes at once, and returns their answers. Each write has only this much time. */
async function sendCrowd(server: TestServer, timeoutMs: number): Promise<RawAnswer[]> {
  const requests = Array.from({ length: CROWD }, () => {
    const requestId = createRequestId();
    const query = createServiceQuery(requestId);

    return server.sendRaw('/v1/write', {
      request_id: requestId,
      mql: query.text,
      params: query.parameters,
      timeout_ms: timeoutMs,
    });
  });

  return Promise.all(requests);
}

test('a query ends when its time is over', async () => {
  await using server = await startServerWithHub();

  await assert.rejects(server.client.query(createEndlessQuery(), { timeoutMs: 20 }), {
    reason: 'deadline_exceeded',
  });
});

test('a program can stop a query that is running', async () => {
  await using server = await startServerWithHub();
  const signal = AbortSignal.timeout(30);

  await assert.rejects(server.client.query(createEndlessQuery(), { signal }), /timeout/i);
});

test('too many writes at once are refused, and have not happened', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const seenErrors = new Set<string | undefined>();
  const hasSeenBoth = () => seenErrors.has('overloaded') && seenErrors.has('writer_busy');

  for (let round = 0; round < MOST_ROUNDS && !hasSeenBoth(); round++) {
    const answers = [...(await sendCrowd(server, 3)), ...(await sendCrowd(server, 5000))];
    for (const { error } of answers.filter((answer) => answer.error)) {
      seenErrors.add(error?.name);
      assert.equal(error?.commit_outcome, 'not_committed');
    }
  }

  assert.ok(hasSeenBoth(), [...seenErrors].join());
});

test('with the client, every write of a crowd gets its turn', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const writes = Array.from({ length: CROWD }, (_, number) =>
    addService(server.client, `crowd-${number}`, { timeoutMs: 50_000 }),
  );

  await Promise.all(writes);

  const services = await server.client.query(ALL_SERVICES);
  assert.equal(services.rows.length, INITIAL_SERVICES + CROWD);
});

const skip =
  process.platform === 'win32' ? 'on Windows, a test cannot ask a program to stop' : false;
test('a query that still runs when the server stops is told so', { skip }, async () => {
  await using server = await startServerWithHub();
  const { text } = createEndlessQuery();
  const request = server.sendRaw('/v1/query', { mql: text, timeout_ms: 60_000 });
  await wait(200);

  await server.askToStop();

  const { error } = await request;
  // On a fast computer, the query can reach its limit before the server stops it.
  assert.match(String(error?.name), /^(cancelled|budget_exceeded)$/);
});
