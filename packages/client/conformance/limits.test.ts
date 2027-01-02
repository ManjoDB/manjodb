import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createRequestId } from '../src/index.ts';
import { wait } from './support/helpers.ts';
import {
  ADD_SERVICE,
  addService,
  createServiceDatabase,
  INITIAL_SERVICES,
} from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';

const STEPS_OF_ENDLESS_QUERY = 8;
const SERVICES_AROUND_HUB = 60;
const CROWD = 200;
const MOST_ROUNDS = 20;

/** Writes a query that goes back and forth between the hub and its neighbours, and finds nothing. */
function createEndlessQuery(): string {
  const lines = ['find s0: Service', 'where s0.key = "hub"'];
  for (let step = 0; step < STEPS_OF_ENDLESS_QUERY; step++) {
    const direction = step % 2 === 0 ? 'from' : 'to';
    lines.push(`follow s${step} through DEPENDS_ON ${direction} s${step + 1}: Service`);
  }

  lines.push(`where s${STEPS_OF_ENDLESS_QUERY}.name = "nobody"`, 'show s0.key');
  return lines.join('\n');
}

/** Starts a server with one service on which many others depend. */
async function startServerWithHub(): Promise<TestServer> {
  const server = await TestServer.start(createServiceDatabase());
  await addService(server.client, 'hub');

  for (let number = 0; number < SERVICES_AROUND_HUB; number++) {
    await addService(server.client, `neighbour-${number}`);
    await server.client.write(
      'write\n  node n: Service by key = $key\n  node hub: Service by key = "hub"\n  connect n through d: DEPENDS_ON to hub\nend',
      { key: `neighbour-${number}` },
    );
  }

  return server;
}

/** Sends many writes at once, and returns the errors. Each write has only this much time. */
async function sendCrowd(server: TestServer, timeoutMs: number) {
  const requests = Array.from({ length: CROWD }, () =>
    server.sendRaw('/v1/write', {
      request_id: createRequestId(),
      mql: ADD_SERVICE,
      params: { key: createRequestId() },
      timeout_ms: timeoutMs,
    }),
  );
  const answers = await Promise.all(requests);

  return answers.filter((answer) => answer.status !== 200).map((answer) => answer.body.error);
}

test('a query ends when its time is over', async () => {
  await using server = await startServerWithHub();

  await assert.rejects(server.client.query(createEndlessQuery(), {}, { timeoutMs: 20 }), {
    reason: 'deadline_exceeded',
  });
});

test('a program can stop a query that is running', async () => {
  await using server = await startServerWithHub();
  const signal = AbortSignal.timeout(30);

  await assert.rejects(server.client.query(createEndlessQuery(), {}, { signal }), /timeout/i);
});

test('too many writes at once are refused, and have not happened', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  const seenErrors = new Set<string>();
  const hasSeenBoth = () => seenErrors.has('overloaded') && seenErrors.has('writer_busy');

  for (let round = 0; round < MOST_ROUNDS && !hasSeenBoth(); round++) {
    const errors = [...(await sendCrowd(server, 3)), ...(await sendCrowd(server, 5000))];
    for (const error of errors) {
      seenErrors.add(error.name);
      assert.equal(error.commit_outcome, 'not_committed');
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

  const services = await server.client.query('find s: Service\nshow s._id\ntake 1000');
  assert.equal(services.rows.length, INITIAL_SERVICES + CROWD);
});

const skip =
  process.platform === 'win32' ? 'on Windows, a test cannot ask a program to stop' : false;
test('a query that still runs when the server stops is told so', { skip }, async () => {
  await using server = await startServerWithHub();
  const request = server.sendRaw('/v1/query', { mql: createEndlessQuery(), timeout_ms: 60_000 });
  await wait(200);

  await server.askToStop();

  const { body } = await request;
  // On a fast computer, the query can reach its limit before the server stops it.
  assert.ok(['cancelled', 'budget_exceeded'].includes(body.error.name), body.error.name);
});
